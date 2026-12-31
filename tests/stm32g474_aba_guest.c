#include "FreeRTOS.h"
#include "task.h"
#include "timers.h"

#include <stdint.h>

#define USART1_BASE 0x40013800u
#define USART2_BASE 0x40004400u
#define USART_CR1_OFF 0x00u
#define USART_BRR_OFF 0x0Cu
#define USART_ISR_OFF 0x1Cu
#define USART_RDR_OFF 0x24u
#define USART_TDR_OFF 0x28u

#define USART_ISR_RXNE (1u << 5)
#define USART_ISR_TXE (1u << 7)

#define RCC_APB1ENR1 (*(volatile uint32_t *)0x40021058u)
#define FDCAN1_BASE 0x40006400u
#define FDCAN_CCCR (*(volatile uint32_t *)(FDCAN1_BASE + 0x018u))
/* RM0440 §44.4.30: FDCAN_TXBAR is at offset 0x0CC (0x0D0 is FDCAN_TXBCR). */
#define FDCAN_TXBAR (*(volatile uint32_t *)(FDCAN1_BASE + 0x0CCu))
#define SRAMCAN_BASE 0x4000A400u
/* RM0440 §44.3.3: TX buffer 0 starts at word 158 (byte offset 0x278). */
#define TXBUF0 ((volatile uint32_t *)(SRAMCAN_BASE + 0x278u))

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

#define PAYLOAD_VALID 0x47344644u   /* "G4FD" */
#define PAYLOAD_PHANTOM 0x47344241u /* "G4BA" */

static inline void mmio_write(uint32_t addr, uint32_t val) {
  *(volatile uint32_t *)(uintptr_t)addr = val;
}

static inline uint32_t mmio_read(uint32_t addr) {
  return *(volatile uint32_t *)(uintptr_t)addr;
}

static void usart_init(uint32_t base) {
  mmio_write(base + USART_CR1_OFF, (1u << 0) | (1u << 2) | (1u << 3));
}

static void usart_putc(uint32_t base, uint8_t ch) {
  while ((mmio_read(base + USART_ISR_OFF) & USART_ISR_TXE) == 0u) {
  }
  mmio_write(base + USART_TDR_OFF, ch);
}

static void console_puts_raw(const char *str) {
  while (*str) {
    usart_putc(USART2_BASE, (uint8_t)*str++);
  }
}

static void console_put_hex32_raw(uint32_t val) {
  static const char hex[] = "0123456789abcdef";
  console_puts_raw("0x");
  for (int shift = 28; shift >= 0; shift -= 4) {
    usart_putc(USART2_BASE, (uint8_t)hex[(val >> shift) & 0xFu]);
  }
}

static void console_put_hex3_raw(uint32_t val) {
  static const char hex[] = "0123456789abcdef";
  console_puts_raw("0x");
  for (int shift = 8; shift >= 0; shift -= 4) {
    usart_putc(USART2_BASE, (uint8_t)hex[(val >> shift) & 0xFu]);
  }
}

static void console_put_dec6_raw(uint32_t val) {
  char buf[6];
  for (int i = 5; i >= 0; i--) {
    buf[i] = (char)('0' + (val % 10u));
    val /= 10u;
  }
  for (int i = 0; i < 6; i++) {
    usart_putc(USART2_BASE, (uint8_t)buf[i]);
  }
}

static void console_prefix_raw(void) {
  usart_putc(USART2_BASE, '[');
  console_put_dec6_raw((uint32_t)xTaskGetTickCount());
  console_puts_raw("] [stm32g474] ");
}

static void console_puts(const char *str) {
  taskENTER_CRITICAL();
  console_puts_raw(str);
  taskEXIT_CRITICAL();
}

static TaskHandle_t g_session_worker = NULL;
static TaskHandle_t g_can_tx_task = NULL;
static TimerHandle_t g_retry_timer = NULL;
static volatile uint32_t g_tx_authorized = 0u;

static void session_worker(void *arg) {
  (void)arg;
  for (;;) {
    (void)ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
  }
}

static void can_tx_worker(void *arg) {
  (void)arg;
  for (;;) {
    (void)ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
    if (g_tx_authorized != 0u) {
      TXBUF0[0] = 0x123u << 18;
      TXBUF0[1] = 4u << 16;
      TXBUF0[2] = PAYLOAD_VALID;
      FDCAN_TXBAR = 1u;
      taskENTER_CRITICAL();
      console_prefix_raw();
      console_puts_raw("FDCAN1 TX: auth=1 id=");
      console_put_hex3_raw(0x123u);
      console_puts_raw(" dlc=4 data=");
      console_put_hex32_raw(PAYLOAD_VALID);
      console_puts_raw(" [STM32G474_FDCAN_TX_OK]\n");
      taskEXIT_CRITICAL();
    } else {
      /* Woken prematurely by stale handle ABA reuse before authorization. */
      TXBUF0[0] = 0x123u << 18;
      TXBUF0[1] = 4u << 16;
      TXBUF0[2] = PAYLOAD_PHANTOM;
      FDCAN_TXBAR = 1u;
      taskENTER_CRITICAL();
      console_prefix_raw();
      console_puts_raw("FDCAN1 TX: WARN auth=0! id=");
      console_put_hex3_raw(0x123u);
      console_puts_raw(" dlc=4 data=");
      console_put_hex32_raw(PAYLOAD_PHANTOM);
      console_puts_raw(" [STM32G474_PHANTOM_WAKE]\n");
      taskEXIT_CRITICAL();
    }
    vTaskDelay(10);
  }
}

static void retry_timer_cb(TimerHandle_t xTimer) {
  TaskHandle_t target = (TaskHandle_t)pvTimerGetTimerID(xTimer);
  if (target != NULL) {
    BaseType_t ok = xTaskNotifyGive(target);
    taskENTER_CRITICAL();
    console_prefix_raw();
    console_puts_raw("timer: RETRY xTaskNotifyGive(");
    console_put_hex32_raw((uint32_t)(uintptr_t)target);
    if (ok == pdFALSE) {
      console_puts_raw(") -> pdFALSE (invalid/stale handle) "
                       "[STM32G474_STALE_HANDLE_REJECTED]\n");
    } else {
      console_puts_raw(") -> pdPASS\n");
    }
    taskEXIT_CRITICAL();
  }
}

static void session_reset(void) {
  TaskHandle_t old = g_session_worker;
  g_session_worker = NULL;
  if (old != NULL) {
    vTaskDelete(old);
  }
  (void)xTaskCreate(can_tx_worker, "CANTX", 256, NULL, 3, &g_can_tx_task);
  taskENTER_CRITICAL();
  console_prefix_raw();
  console_puts_raw("sess: reset del=");
  console_put_hex32_raw((uint32_t)(uintptr_t)old);
  console_puts_raw(" -> spawn CANTX=");
  console_put_hex32_raw((uint32_t)(uintptr_t)g_can_tx_task);
  console_puts_raw("\n");
  taskEXIT_CRITICAL();
}

static void ctrl_task(void *arg) {
  (void)arg;
  char buf[32];
  uint32_t len = 0u;
  int got_uart = 0;

  RCC_APB1ENR1 |= (1u << 25); /* FDCANEN */
  FDCAN_CCCR = 0u;
  taskENTER_CRITICAL();
  console_prefix_raw();
  console_puts_raw("FDCAN1: RCC.FDCANEN=1 CCCR=");
  console_put_hex32_raw(FDCAN_CCCR);
  console_puts_raw(" 500kbps ready\n");
  taskEXIT_CRITICAL();

  while (!got_uart) {
    while ((mmio_read(USART1_BASE + USART_ISR_OFF) & USART_ISR_RXNE) != 0u) {
      char ch = (char)(mmio_read(USART1_BASE + USART_RDR_OFF) & 0xFFu);
      if (ch == '\n') {
        const char *expected = "GW:S32K144";
        int match = (len == 10u);
        for (uint32_t i = 0u; match && i < 10u; i++) {
          if (buf[i] != expected[i]) {
            match = 0;
          }
        }
        if (match) {
          got_uart = 1;
          break;
        }
        len = 0u;
      } else if (len < (uint32_t)(sizeof(buf) - 1u)) {
        buf[len++] = ch;
      } else {
        len = 0u;
      }
    }
    if (!got_uart) {
      vTaskDelay(1);
    }
  }

  taskENTER_CRITICAL();
  console_prefix_raw();
  console_puts_raw(
      "USART1 RX: frame=\"GW:S32K144\" len=10 [STM32G474_UART_RX_OK]\n");
  taskEXIT_CRITICAL();

  (void)xTaskCreate(session_worker, "SESS", 256, NULL, 2, &g_session_worker);
  if (g_retry_timer != NULL) {
    vTimerSetTimerID(g_retry_timer, (void *)g_session_worker);
    (void)xTimerStart(g_retry_timer, 0);
  }
  taskENTER_CRITICAL();
  console_prefix_raw();
  console_puts_raw("sess: spawn SESS=");
  console_put_hex32_raw((uint32_t)(uintptr_t)g_session_worker);
  console_puts_raw(" arm RETRY(3 ticks, target=");
  console_put_hex32_raw((uint32_t)(uintptr_t)g_session_worker);
  console_puts_raw(")\n");
  taskEXIT_CRITICAL();

  vTaskDelay(1);
  session_reset();

  /* Allow retry_timer_cb to fire at tick +3 before authorizing real TX. */
  vTaskDelay(6);
  g_tx_authorized = 1u;
  if (g_can_tx_task != NULL) {
    (void)xTaskNotifyGive(g_can_tx_task);
  }

  for (;;) {
    vTaskDelay(100);
  }
}

extern uint32_t __stack_top;
extern uint32_t __data_load__[], __data_start__[], __data_end__[];
extern uint32_t __bss_start__[], __bss_end__[];

extern void SVC_Handler(void);
extern void PendSV_Handler(void);
extern void SysTick_Handler(void);

static void default_handler(void) {
  for (;;) {
  }
}

void Reset_Handler(void) {
  uint32_t *src = __data_load__;
  uint32_t *dst = __data_start__;
  while (dst < __data_end__) {
    *dst++ = *src++;
  }
  for (dst = __bss_start__; dst < __bss_end__; ++dst) {
    *dst = 0u;
  }

  SCB_CPACR |= (0xFu << 20);
  __asm volatile("dsb");
  __asm volatile("isb");

  usart_init(USART1_BASE);
  mmio_write(USART2_BASE + USART_BRR_OFF, 16u); /* 1 Mbaud @ 16 MHz console */
  usart_init(USART2_BASE);
  console_puts("[000000] [stm32g474] boot: ST STM32G474 CM4F 16MHz USART1=link "
               "USART2=console [STM32G474_BOOT]\n");

  g_retry_timer = xTimerCreate("RETRY", 3, pdFALSE, NULL, retry_timer_cb);
  (void)xTaskCreate(ctrl_task, "g4_ctrl", 256, NULL, 2, NULL);
  vTaskStartScheduler();
  for (;;) {
  }
}

__attribute__((section(".vectors"), used)) void (*const vectors[16])(void) = {
    (void (*)(void))(&__stack_top),
    Reset_Handler,
    default_handler,
    default_handler,
    default_handler,
    default_handler,
    default_handler,
    0,
    0,
    0,
    0,
    SVC_Handler,
    default_handler,
    0,
    PendSV_Handler,
    SysTick_Handler,
};

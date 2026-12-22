#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define UART0_BASE 0x40001000u
#define UART1_BASE 0x4000B000u
#define UART_DR_OFF 0x00u
#define UART_FR_OFF 0x18u
#define UART_FR_RXFE (1u << 4)
#define UART_FR_TXFF (1u << 5)

#define RFC_PWR_PWMCLKEN (*(volatile uint32_t *)0x40040000u)
#define RFC_DBELL_CMDR (*(volatile uint32_t *)0x40041000u)
#define RFC_DBELL_RFCPEIFG (*(volatile uint32_t *)0x40041010u)
#define RFC_RAT_RATCH0VAL (*(volatile uint32_t *)0x40043080u)

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static inline void mmio_write(uint32_t addr, uint32_t val) {
  *(volatile uint32_t *)(uintptr_t)addr = val;
}

static inline uint32_t mmio_read(uint32_t addr) {
  return *(volatile uint32_t *)(uintptr_t)addr;
}

static void uart_putc(uint32_t base, uint8_t ch) {
  while ((mmio_read(base + UART_FR_OFF) & UART_FR_TXFF) != 0u) {
  }
  mmio_write(base + UART_DR_OFF, ch);
}

static void console_puts(const char *s) {
  while (*s) {
    uart_putc(UART0_BASE, (uint8_t)*s++);
  }
}

static uint8_t g_rf_rx_buf[64];
static volatile uint32_t g_rf_rx_cmd[6];

static void relay_task(void *arg) {
  (void)arg;
  RFC_PWR_PWMCLKEN = 0x3u;
  RFC_RAT_RATCH0VAL = 0x1000u;

  g_rf_rx_cmd[0] = 0x2802u; /* CMD_IEEE_RX */
  g_rf_rx_cmd[1] = 0u;
  g_rf_rx_cmd[2] = 0u;
  g_rf_rx_cmd[3] = 0u;
  g_rf_rx_cmd[4] = (uint32_t)(uintptr_t)&g_rf_rx_buf[0];
  g_rf_rx_cmd[5] = 0u;
  RFC_DBELL_CMDR = (uint32_t)(uintptr_t)&g_rf_rx_cmd[0];

  while (((g_rf_rx_cmd[0] >> 16) & (1u << 10)) == 0u) {
    vTaskDelay(1);
  }

  if (g_rf_rx_buf[9] == 'H' && g_rf_rx_buf[10] == '2' &&
      g_rf_rx_buf[11] == 'R' && g_rf_rx_buf[12] == 'F') {
    const char *msg = "RF:CC1354\n";
    while (*msg) {
      uart_putc(UART0_BASE, (uint8_t)*msg++);
    }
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

  mmio_write(UART0_BASE + 0x30u, 0x301u); /* UARTEN | TXE | RXE */
  (void)xTaskCreate(relay_task, "cc_relay", 256, NULL, 2, NULL);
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

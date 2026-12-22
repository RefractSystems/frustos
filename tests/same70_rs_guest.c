#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define USART0_BASE 0x40024000u
#define US_CR (*(volatile uint32_t *)(USART0_BASE + 0x00u))
#define US_MR (*(volatile uint32_t *)(USART0_BASE + 0x04u))
#define US_CSR (*(volatile uint32_t *)(USART0_BASE + 0x14u))
#define US_THR (*(volatile uint32_t *)(USART0_BASE + 0x1Cu))
#define US_BRGR (*(volatile uint32_t *)(USART0_BASE + 0x20u))

#define MCAN0_BASE 0x40030000u
#define MCAN_CCCR (*(volatile uint32_t *)(MCAN0_BASE + 0x018u))
#define MCAN_RXF0S (*(volatile uint32_t *)(MCAN0_BASE + 0x0A4u))
#define MCAN_RXF0A (*(volatile uint32_t *)(MCAN0_BASE + 0x0A8u))
#define MCAN_RXF0_DATA (*(volatile uint32_t *)(MCAN0_BASE + 0x200u + 0x100u + 8u))

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static void usart0_init(void) {
  US_CR = 0x0Cu;
  US_MR = 0x000008C0u;
  US_BRGR = 26u;
  US_CR = 0x40u;
}

static void console_puts(const char *s) {
  taskENTER_CRITICAL();
  while (*s) {
    while ((US_CSR & 0x02u) == 0u) {
    }
    US_THR = (uint32_t)(uint8_t)*s++;
  }
  taskEXIT_CRITICAL();
}

static void mcan_rx_task(void *arg) {
  (void)arg;
  MCAN_CCCR = 0u;

  while ((MCAN_RXF0S & 0x7Fu) == 0u) {
    vTaskDelay(1);
  }

  uint32_t data = MCAN_RXF0_DATA;
  MCAN_RXF0A = 0u;
  if (data == 0x46373635u) {
    console_puts("SAME70_MCAN_RX_OK\n");
  } else {
    console_puts("SAME70_MCAN_RX_BAD\n");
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

  usart0_init();
  console_puts("SAME70_FRUSTOS_BOOT\n");
  (void)xTaskCreate(mcan_rx_task, "same70_rx", 256, NULL, 2, NULL);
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

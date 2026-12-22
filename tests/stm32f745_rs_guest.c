#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define USART1_BASE 0x40011000u
#define USART2_BASE 0x40004400u
#define USART_CR1_OFF 0x00u
#define USART_ISR_OFF 0x1Cu
#define USART_TDR_OFF 0x28u
#define USART_ISR_TXE (1u << 7)

#define CAN1_BASE 0x40006400u
#define CAN1_MCR (*(volatile uint32_t *)(CAN1_BASE + 0x00u))
#define CAN1_RF0R (*(volatile uint32_t *)(CAN1_BASE + 0x0Cu))
#define CAN1_RI0R (*(volatile uint32_t *)(CAN1_BASE + 0x1B0u))
#define CAN1_RDL0R (*(volatile uint32_t *)(CAN1_BASE + 0x1B8u))
#define CAN1_FMR (*(volatile uint32_t *)(CAN1_BASE + 0x200u))
#define CAN1_FS1R (*(volatile uint32_t *)(CAN1_BASE + 0x20Cu))
#define CAN1_FA1R (*(volatile uint32_t *)(CAN1_BASE + 0x21Cu))
#define CAN1_F0R1 (*(volatile uint32_t *)(CAN1_BASE + 0x240u))
#define CAN1_F0R2 (*(volatile uint32_t *)(CAN1_BASE + 0x244u))

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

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

static void usart_puts(uint32_t base, const char *s) {
  while (*s) {
    usart_putc(base, (uint8_t)*s++);
  }
}

static void console_puts(const char *s) {
  taskENTER_CRITICAL();
  usart_puts(USART1_BASE, s);
  taskEXIT_CRITICAL();
}

static void relay_task(void *arg) {
  (void)arg;
  CAN1_FMR = 1u;
  CAN1_F0R1 = 0u;
  CAN1_F0R2 = 0u;
  CAN1_FS1R = 1u;
  CAN1_FA1R = 1u;
  CAN1_FMR = 0u;
  CAN1_MCR = 0u;

  while ((CAN1_RF0R & 3u) == 0u) {
    vTaskDelay(1);
  }

  uint32_t data = CAN1_RDL0R;
  CAN1_RF0R = (1u << 5); /* RFOM0 */
  if (data != 0x46343237u) {
    console_puts("STM32F745_CAN_RX_BAD\n");
    for (;;) {
      vTaskDelay(100);
    }
  }
  console_puts("STM32F745_CAN_RX_OK\n");

  usart_puts(USART2_BASE, "CAN:F427\n");
  console_puts("STM32F745_UART_TX_OK\n");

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
  usart_init(USART2_BASE);
  console_puts("STM32F745_FRUSTOS_BOOT\n");

  (void)xTaskCreate(relay_task, "f745_relay", 256, NULL, 2, NULL);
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

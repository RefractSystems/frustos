#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define RCC_BASE 0x40023800u
#define RCC_CR (*(volatile uint32_t *)(RCC_BASE + 0x00u))
#define RCC_APB1ENR (*(volatile uint32_t *)(RCC_BASE + 0x40u))
#define RCC_APB2ENR (*(volatile uint32_t *)(RCC_BASE + 0x44u))

#define USART1_BASE 0x40011000u
#define USART2_BASE 0x40004400u
#define USART_SR_OFF 0x00u
#define USART_DR_OFF 0x04u
#define USART_BRR_OFF 0x08u
#define USART_CR1_OFF 0x0Cu

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static inline void mmio_write(uint32_t addr, uint32_t val) {
  *(volatile uint32_t *)(uintptr_t)addr = val;
}

static inline uint32_t mmio_read(uint32_t addr) {
  return *(volatile uint32_t *)(uintptr_t)addr;
}

static void usart_init(uint32_t base) {
  mmio_write(base + USART_BRR_OFF, 139u);
  mmio_write(base + USART_CR1_OFF, (1u << 13) | (1u << 3) | (1u << 2));
}

static void usart_puts(uint32_t base, const char *s) {
  while (*s) {
    while ((mmio_read(base + USART_SR_OFF) & (1u << 7)) == 0u) {
    }
    mmio_write(base + USART_DR_OFF, (uint32_t)(uint8_t)*s++);
  }
}

static void console_puts(const char *s) {
  taskENTER_CRITICAL();
  usart_puts(USART1_BASE, s);
  taskEXIT_CRITICAL();
}

static void uart_tx_task(void *arg) {
  (void)arg;
  vTaskDelay(10);
  usart_puts(USART2_BASE, "H7:F439\n");
  console_puts("STM32F439_UART_TX_OK\n");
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

  RCC_CR |= (1u << 16);
  RCC_APB1ENR |= (1u << 17); /* USART2EN */
  RCC_APB2ENR |= (1u << 4);  /* USART1EN */
  usart_init(USART1_BASE);
  usart_init(USART2_BASE);

  console_puts("STM32F439_FRUSTOS_BOOT\n");
  (void)xTaskCreate(uart_tx_task, "f439_tx", 256, NULL, 2, NULL);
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

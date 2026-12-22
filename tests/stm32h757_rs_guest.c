#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define RCC_APB1HENR (*(volatile uint32_t *)0x580244ECu)

#define USART1_BASE 0x40011000u
#define USART_CR1_OFF 0x00u
#define USART_ISR_OFF 0x1Cu
#define USART_TDR_OFF 0x28u
#define USART_ISR_TXE (1u << 7)

#define FDCAN1_BASE 0x4000A000u
#define FDCAN_CCCR (*(volatile uint32_t *)(FDCAN1_BASE + 0x018u))
#define FDCAN_RXF0S (*(volatile uint32_t *)(FDCAN1_BASE + 0x0A4u))
#define FDCAN_RXF0A (*(volatile uint32_t *)(FDCAN1_BASE + 0x0A8u))
#define SRAMCAN_BASE 0x4000AC00u
#define RXF0_BASE (SRAMCAN_BASE + 0x100u)

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static void console_puts(const char *s) {
  taskENTER_CRITICAL();
  while (*s) {
    while ((*(volatile uint32_t *)(USART1_BASE + USART_ISR_OFF) &
            USART_ISR_TXE) == 0u) {
    }
    *(volatile uint32_t *)(USART1_BASE + USART_TDR_OFF) =
        (uint32_t)(uint8_t)*s++;
  }
  taskEXIT_CRITICAL();
}

static void fdcan_rx_task(void *arg) {
  (void)arg;
  *(volatile uint32_t *)0x58024400u |= (1u << 16); /* HSEON */
  RCC_APB1HENR |= (1u << 8); /* FDCANEN */
  FDCAN_CCCR = 0u;

  while ((FDCAN_RXF0S & 0x7Fu) == 0u) {
    vTaskDelay(1);
  }

  uint32_t gi = (FDCAN_RXF0S >> 8) & 0x3Fu;
  volatile uint32_t *elem = (volatile uint32_t *)(RXF0_BASE + gi * 72u);
  uint32_t data = elem[2];
  FDCAN_RXF0A = gi;

  if (data == 0x48373533u) {
    console_puts("STM32H757_FDCAN_RX_OK\n");
  } else {
    console_puts("STM32H757_FDCAN_RX_BAD\n");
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

  *(volatile uint32_t *)(USART1_BASE + USART_CR1_OFF) =
      (1u << 0) | (1u << 2) | (1u << 3);
  console_puts("STM32H757_FRUSTOS_BOOT\n");

  (void)xTaskCreate(fdcan_rx_task, "h757_rx", 256, NULL, 2, NULL);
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

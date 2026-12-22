#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define RCC_BASE 0x40023800u
#define RCC_CR (*(volatile uint32_t *)(RCC_BASE + 0x00u))
#define RCC_APB1ENR (*(volatile uint32_t *)(RCC_BASE + 0x40u))
#define RCC_APB2ENR (*(volatile uint32_t *)(RCC_BASE + 0x44u))

#define USART1_BASE 0x40011000u
#define USART1_SR (*(volatile uint32_t *)(USART1_BASE + 0x00u))
#define USART1_DR (*(volatile uint32_t *)(USART1_BASE + 0x04u))
#define USART1_BRR (*(volatile uint32_t *)(USART1_BASE + 0x08u))
#define USART1_CR1 (*(volatile uint32_t *)(USART1_BASE + 0x0Cu))

#define CAN1_BASE 0x40006400u
#define CAN1_MCR (*(volatile uint32_t *)(CAN1_BASE + 0x00u))
#define CAN1_MSR (*(volatile uint32_t *)(CAN1_BASE + 0x04u))
#define CAN1_TI0R (*(volatile uint32_t *)(CAN1_BASE + 0x180u))
#define CAN1_TDT0R (*(volatile uint32_t *)(CAN1_BASE + 0x184u))
#define CAN1_TDL0R (*(volatile uint32_t *)(CAN1_BASE + 0x188u))
#define CAN1_TDH0R (*(volatile uint32_t *)(CAN1_BASE + 0x18Cu))

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static void console_puts(const char *s) {
  taskENTER_CRITICAL();
  while (*s) {
    while ((USART1_SR & (1u << 7)) == 0u) {
    }
    USART1_DR = (uint32_t)(uint8_t)*s++;
  }
  taskEXIT_CRITICAL();
}

static void can_tx_task(void *arg) {
  (void)arg;
  CAN1_MCR = 0u; /* Exit INRQ and SLEEP */
  vTaskDelay(10);
  CAN1_TDT0R = 4u;
  CAN1_TDL0R = 0x46343237u; /* "F427" */
  CAN1_TDH0R = 0u;
  CAN1_TI0R = (0x123u << 21) | 1u; /* STID=0x123, TXRQ=1 */
  console_puts("STM32F427_CAN_TX_OK\n");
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
  RCC_APB1ENR |= (1u << 25); /* CAN1EN */
  RCC_APB2ENR |= (1u << 4);  /* USART1EN */
  USART1_BRR = 139u;
  USART1_CR1 = (1u << 13) | (1u << 3) | (1u << 2);

  console_puts("STM32F427_FRUSTOS_BOOT\n");
  (void)xTaskCreate(can_tx_task, "f427_tx", 256, NULL, 2, NULL);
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

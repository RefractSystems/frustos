#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define SCI0_BASE 0x40118000u
#define SCI0_SMR (*(volatile uint8_t *)(SCI0_BASE + 0x00u))
#define SCI0_BRR (*(volatile uint8_t *)(SCI0_BASE + 0x01u))
#define SCI0_SCR (*(volatile uint8_t *)(SCI0_BASE + 0x02u))
#define SCI0_TDR (*(volatile uint8_t *)(SCI0_BASE + 0x03u))

#define CANFD_BASE 0x400B0000u
#define CANFD_CFDC0CTR (*(volatile uint32_t *)(CANFD_BASE + 0x04u))
#define CANFD_CFDGCTR (*(volatile uint32_t *)(CANFD_BASE + 0x88u))
#define CANFD_CFDRFSTS0 (*(volatile uint32_t *)(CANFD_BASE + 0xE0u))
#define CANFD_RXF0_ID (*(volatile uint32_t *)(CANFD_BASE + 0x6000u))
#define CANFD_RXF0_DATA (*(volatile uint32_t *)(CANFD_BASE + 0x600Cu))

#define ETHERC0_BASE 0x40114100u
#define ETHERC0_ECMR (*(volatile uint32_t *)(ETHERC0_BASE + 0x00u))
#define ETHERC0_MPR (*(volatile uint32_t *)(ETHERC0_BASE + 0x58u))
#define ETHERC0_TX_BUF ((volatile uint32_t *)(ETHERC0_BASE + 0x200u))

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static void sci0_init(void) {
  SCI0_SCR = 0u;
  SCI0_SMR = 0u;
  SCI0_BRR = 25u;
  SCI0_SCR = 0x20u; /* TE = 1 */
}

static void console_puts_raw(const char *str) {
  while (*str) {
    SCI0_TDR = (uint8_t)*str++;
  }
}

static void console_put_hex32_raw(uint32_t val) {
  static const char hex[] = "0123456789abcdef";
  console_puts_raw("0x");
  for (int shift = 28; shift >= 0; shift -= 4) {
    SCI0_TDR = (uint8_t)hex[(val >> shift) & 0xFu];
  }
}

static void console_put_hex3_raw(uint32_t val) {
  static const char hex[] = "0123456789abcdef";
  console_puts_raw("0x");
  for (int shift = 8; shift >= 0; shift -= 4) {
    SCI0_TDR = (uint8_t)hex[(val >> shift) & 0xFu];
  }
}

static void console_put_dec6_raw(uint32_t val) {
  char buf[6];
  for (int i = 5; i >= 0; i--) {
    buf[i] = (char)('0' + (val % 10u));
    val /= 10u;
  }
  for (int i = 0; i < 6; i++) {
    SCI0_TDR = (uint8_t)buf[i];
  }
}

static void console_prefix_raw(void) {
  SCI0_TDR = (uint8_t)'[';
  console_put_dec6_raw((uint32_t)xTaskGetTickCount());
  console_puts_raw("] [ra6m5] ");
}

static void console_puts(const char *str) {
  taskENTER_CRITICAL();
  console_puts_raw(str);
  taskEXIT_CRITICAL();
}

static void relay_task(void *arg) {
  (void)arg;
  CANFD_CFDGCTR = 2u;
  CANFD_CFDC0CTR = 2u;
  ETHERC0_ECMR = 0x62u;

  while ((CANFD_CFDRFSTS0 & 1u) != 0u) {
    vTaskDelay(1);
  }

  uint32_t rx_id = CANFD_RXF0_ID & 0x7FFu;
  uint32_t rx_data = CANFD_RXF0_DATA;
  if (rx_id != 0x123u || rx_data != 0x47344644u) {
    taskENTER_CRITICAL();
    console_prefix_raw();
    console_puts_raw("CANFD0 RX: ERR unexpected frame id=");
    console_put_hex3_raw(rx_id);
    console_puts_raw(" data=");
    console_put_hex32_raw(rx_data);
    console_puts_raw(" (expect id=0x123 data=0x47344644) -> drop, relay halted "
                     "[RA6M5_CANFD_RX_BAD]\n");
    taskEXIT_CRITICAL();
    for (;;) {
      vTaskDelay(100);
    }
  }
  taskENTER_CRITICAL();
  console_prefix_raw();
  console_puts_raw("CANFD0 RX: id=");
  console_put_hex3_raw(rx_id);
  console_puts_raw(" dlc=4 data=");
  console_put_hex32_raw(rx_data);
  console_puts_raw(" -> fwd ETHERC0 [RA6M5_CANFD_RX_OK]\n");
  taskEXIT_CRITICAL();

  /* Build 60-byte no-FCS Ethernet frame in ETHERC0 TX buffer (ETH_ZLEN = 60).
   */
  ETHERC0_TX_BUF[0] = 0x03020102u;
  ETHERC0_TX_BUF[1] = 0x11020504u;
  ETHERC0_TX_BUF[2] = 0x55443322u;
  ETHERC0_TX_BUF[3] = 0xBBAAB588u;
  ETHERC0_TX_BUF[4] = 0x46364152u;
  ETHERC0_TX_BUF[5] = rx_data;
  for (uint32_t i = 6u; i < 15u; i++) {
    ETHERC0_TX_BUF[i] = 0u;
  }
  ETHERC0_MPR = (60u << 16) | 1u;
  taskENTER_CRITICAL();
  console_prefix_raw();
  console_puts_raw(
      "ETHERC0 TX: len=60 dst=02:01:02:03:04:05 src=02:11:22:33:44:55 "
      "type=0x88b5 tag=0x46364152 [RA6M5_ETH_TX_OK]\n");
  taskEXIT_CRITICAL();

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

  sci0_init();
  console_puts("[000000] [ra6m5] boot: Renesas RA6M5 CM33 200MHz CANFD0=0x2 "
               "ETHERC0.ECMR=0x62 [RA6M5_FRUSTOS_BOOT]\n");

  (void)xTaskCreate(relay_task, "ra6_relay", 256, NULL, 2, NULL);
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

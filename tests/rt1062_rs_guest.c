#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define LPUART1_BASE 0x40184000u
#define LPUART1_STAT (*(volatile uint32_t *)(LPUART1_BASE + 0x14u))
#define LPUART1_CTRL (*(volatile uint32_t *)(LPUART1_BASE + 0x18u))
#define LPUART1_DATA (*(volatile uint32_t *)(LPUART1_BASE + 0x1Cu))
#define LPUART_STAT_TDRE (1u << 23)
#define LPUART_CTRL_TE (1u << 19)
#define LPUART_CTRL_RE (1u << 18)

#define ENET_BASE 0x402D8000u
#define ENET_RDAR (*(volatile uint32_t *)(ENET_BASE + 0x0010u))
#define ENET_ECR (*(volatile uint32_t *)(ENET_BASE + 0x0024u))
#define ENET_RDSR (*(volatile uint32_t *)(ENET_BASE + 0x0180u))
#define ENET_TDSR (*(volatile uint32_t *)(ENET_BASE + 0x0184u))
#define ENET_MRBR (*(volatile uint32_t *)(ENET_BASE + 0x0188u))

#define ECR_ETHEREN (1u << 1)
#define ECR_DBSWP (1u << 8)
#define RDAR_ACTIVE (1u << 24)
#define BD_RX_EMPTY 0x8000u
#define BD_WRAP 0x2000u

#define TX_RING 0x20004000u
#define RX_RING 0x20004100u
#define RX_BUF0 0x20006000u
#define RING_DESCS 4u
#define RX_BUF_BYTES 0x600u

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

typedef struct {
  uint16_t length;
  uint16_t control;
  uint32_t buffer;
} enet_bd_t;

static void console_putc_raw(char c) {
  while ((LPUART1_STAT & LPUART_STAT_TDRE) == 0u) {
  }
  LPUART1_DATA = (uint32_t)(uint8_t)c;
}

static void console_puts_raw(const char *str) {
  while (*str) {
    console_putc_raw(*str++);
  }
}

static void console_put_hex32_raw(uint32_t val) {
  static const char hex[] = "0123456789abcdef";
  console_puts_raw("0x");
  for (int shift = 28; shift >= 0; shift -= 4) {
    console_putc_raw(hex[(val >> shift) & 0xFu]);
  }
}

static void console_put_hex8_raw(uint8_t val) {
  static const char hex[] = "0123456789abcdef";
  console_putc_raw(hex[(val >> 4) & 0xFu]);
  console_putc_raw(hex[val & 0xFu]);
}

static void console_put_dec_raw(uint32_t val) {
  char buf[10];
  int len = 0;
  if (val == 0u) {
    console_putc_raw('0');
    return;
  }
  while (val > 0u) {
    buf[len++] = (char)('0' + (val % 10u));
    val /= 10u;
  }
  for (int i = len - 1; i >= 0; i--) {
    console_putc_raw(buf[i]);
  }
}

static void console_put_dec6_raw(uint32_t val) {
  char buf[6];
  for (int i = 5; i >= 0; i--) {
    buf[i] = (char)('0' + (val % 10u));
    val /= 10u;
  }
  for (int i = 0; i < 6; i++) {
    console_putc_raw(buf[i]);
  }
}

static void console_put_mac_raw(const volatile uint8_t *mac) {
  for (int i = 0; i < 6; i++) {
    if (i > 0) {
      console_putc_raw(':');
    }
    console_put_hex8_raw(mac[i]);
  }
}

static void console_prefix_raw(void) {
  console_putc_raw('[');
  console_put_dec6_raw((uint32_t)xTaskGetTickCount());
  console_puts_raw("] [rt1062] ");
}

static void console_puts(const char *str) {
  taskENTER_CRITICAL();
  console_puts_raw(str);
  taskEXIT_CRITICAL();
}

static void eth_rx_task(void *arg) {
  (void)arg;
  for (uint32_t i = 0u; i < RING_DESCS; i++) {
    enet_bd_t *bd = &((enet_bd_t *)RX_RING)[i];
    bd->buffer = RX_BUF0 + i * RX_BUF_BYTES;
    bd->length = 0u;
    bd->control =
        (uint16_t)(BD_RX_EMPTY | (i == RING_DESCS - 1u ? BD_WRAP : 0u));
  }
  ENET_RDSR = RX_RING;
  ENET_TDSR = TX_RING;
  ENET_MRBR = RX_BUF_BYTES;
  ENET_ECR = ECR_ETHEREN | ECR_DBSWP;
  ENET_RDAR = RDAR_ACTIVE;

  for (;;) {
    for (uint32_t i = 0u; i < RING_DESCS; i++) {
      enet_bd_t *bd = &((enet_bd_t *)RX_RING)[i];
      if ((bd->control & BD_RX_EMPTY) == 0u && bd->length != 0u) {
        volatile uint8_t *bytes =
            (volatile uint8_t *)(uintptr_t)(RX_BUF0 + i * RX_BUF_BYTES);
        volatile uint32_t *words =
            (volatile uint32_t *)(uintptr_t)(RX_BUF0 + i * RX_BUF_BYTES);
        taskENTER_CRITICAL();
        console_prefix_raw();
        if (words[4] == 0x46364152u && words[5] == 0x47344644u) {
          console_puts_raw("ENET RX: bd[");
          console_put_dec_raw(i);
          console_puts_raw("] len=");
          console_put_dec_raw((uint32_t)bd->length);
          console_puts_raw(" dst=");
          console_put_mac_raw(&bytes[0]);
          console_puts_raw(" src=");
          console_put_mac_raw(&bytes[6]);
          console_puts_raw(" type=0x");
          console_put_hex8_raw(bytes[12]);
          console_put_hex8_raw(bytes[13]);
          console_puts_raw(" w4=");
          console_put_hex32_raw(words[4]);
          console_puts_raw(" w5=");
          console_put_hex32_raw(words[5]);
          console_puts_raw(" [RT1062_ETH_RX_OK]\n");
        } else {
          console_puts_raw("ENET RX: bd[");
          console_put_dec_raw(i);
          console_puts_raw("] ERR len=");
          console_put_dec_raw((uint32_t)bd->length);
          console_puts_raw(" w4=");
          console_put_hex32_raw(words[4]);
          console_puts_raw(" w5=");
          console_put_hex32_raw(words[5]);
          console_puts_raw(" [RT1062_ETH_RX_BAD]\n");
        }
        taskEXIT_CRITICAL();
        for (;;) {
          vTaskDelay(100);
        }
      }
    }
    vTaskDelay(1);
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

  LPUART1_CTRL = LPUART_CTRL_TE | LPUART_CTRL_RE;
  console_puts("[000000] [rt1062] boot: NXP i.MX RT1062 CM7 25MHz "
               "ENET.RDSR=0x20004100 (4x1536B) [RT1062_FRUSTOS_BOOT]\n");

  (void)xTaskCreate(eth_rx_task, "rt_eth_rx", 256, NULL, 2, NULL);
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

#ifndef FREERTOS_H
#define FREERTOS_H

#include <stddef.h>
#include <stdint.h>

#if defined(__has_include)
#if __has_include("FreeRTOSConfig.h")
#include "FreeRTOSConfig.h"
#endif
#endif

#ifdef __cplusplus
extern "C" {
#endif

typedef int32_t BaseType_t;
typedef uint32_t UBaseType_t;
typedef uint32_t TickType_t;
typedef uint32_t StackType_t;

typedef TickType_t EventBits_t;

typedef void (*TaskFunction_t)(void *pvParameters);

typedef void *TaskHandle_t;
typedef void *QueueHandle_t;
typedef QueueHandle_t SemaphoreHandle_t;
typedef void *EventGroupHandle_t;

#define pdFALSE ((BaseType_t)0)
#define pdTRUE ((BaseType_t)1)
#define pdPASS (pdTRUE)
#define pdFAIL (pdFALSE)
#define errQUEUE_EMPTY ((BaseType_t)0)
#define errQUEUE_FULL ((BaseType_t)0)
#define portMAX_DELAY ((TickType_t)0xFFFFFFFFu)

typedef struct xSTATIC_TASK {
  uint32_t opaque[32];
} __attribute__((aligned(8))) StaticTask_t;

typedef struct xSTATIC_QUEUE {
  uint32_t opaque[24];
} __attribute__((aligned(8))) StaticQueue_t;

typedef StaticQueue_t StaticSemaphore_t;

typedef struct xSTATIC_EVENT_GROUP {
  uint32_t opaque[8];
} __attribute__((aligned(8))) StaticEventGroup_t;

typedef struct HeapStats {
  size_t xAvailableHeapSpaceInBytes;
  size_t xSizeOfLargestFreeBlockInBytes;
  size_t xSizeOfSmallestFreeBlockInBytes;
  size_t xNumberOfFreeBlocks;
  size_t xMinimumEverFreeBytesRemaining;
  size_t xNumberOfSuccessfulAllocations;
  size_t xNumberOfSuccessfulFrees;
} HeapStats_t;

typedef struct HeapRegion {
  uint8_t *pucStartAddress;
  size_t xSizeInBytes;
} HeapRegion_t;

void *pvPortMalloc(size_t xWantedSize);
void vPortFree(void *pv);
size_t xPortGetFreeHeapSize(void);
size_t xPortGetMinimumEverFreeHeapSize(void);
void vPortGetHeapStats(HeapStats_t *pxHeapStats);
void vPortDefineHeapRegions(const HeapRegion_t *pxHeapRegions);
void vApplicationMallocFailedHook(void);
void vPortConfigureSysTick(uint32_t cpu_hz, uint32_t tick_hz);

#ifdef __cplusplus
}
#endif

#endif /* FREERTOS_H */

#ifndef SEMPHR_H
#define SEMPHR_H

#include "FreeRTOS.h"
#include "queue.h"

#ifdef __cplusplus
extern "C" {
#endif

QueueHandle_t xQueueCreateMutex(uint8_t ucQueueType);
QueueHandle_t xQueueCreateMutexStatic(uint8_t ucQueueType,
                                      StaticQueue_t *pxStaticQueue);
QueueHandle_t xQueueCreateCountingSemaphore(UBaseType_t uxMaxCount,
                                            UBaseType_t uxInitialCount);
QueueHandle_t xQueueCreateCountingSemaphoreStatic(UBaseType_t uxMaxCount,
                                                  UBaseType_t uxInitialCount,
                                                  StaticQueue_t *pxStaticQueue);
BaseType_t xQueueSemaphoreTake(QueueHandle_t xQueue, TickType_t xTicksToWait);
BaseType_t xQueueTakeMutexRecursive(QueueHandle_t xMutex,
                                    TickType_t xTicksToWait);
BaseType_t xQueueGiveMutexRecursive(QueueHandle_t xMutex);
TaskHandle_t xQueueGetMutexHolder(QueueHandle_t xSemaphore);
TaskHandle_t xQueueGetMutexHolderFromISR(QueueHandle_t xSemaphore);

#define xSemaphoreCreateBinary() \
  xQueueGenericCreate((UBaseType_t)1, (UBaseType_t)0, \
                      queueQUEUE_TYPE_BINARY_SEMAPHORE)

#define xSemaphoreCreateBinaryStatic(pxSemaphoreBuffer) \
  xQueueGenericCreateStatic((UBaseType_t)1, (UBaseType_t)0, NULL, \
                            (pxSemaphoreBuffer), \
                            queueQUEUE_TYPE_BINARY_SEMAPHORE)

#define xSemaphoreCreateCounting(uxMaxCount, uxInitialCount) \
  xQueueCreateCountingSemaphore((uxMaxCount), (uxInitialCount))

#define xSemaphoreCreateCountingStatic(uxMaxCount, uxInitialCount, pxSemaphoreBuffer) \
  xQueueCreateCountingSemaphoreStatic((uxMaxCount), (uxInitialCount), \
                                      (pxSemaphoreBuffer))

#define xSemaphoreCreateMutex() xQueueCreateMutex(queueQUEUE_TYPE_MUTEX)

#define xSemaphoreCreateMutexStatic(pxMutexBuffer) \
  xQueueCreateMutexStatic(queueQUEUE_TYPE_MUTEX, (pxMutexBuffer))

#define xSemaphoreCreateRecursiveMutex() \
  xQueueCreateMutex(queueQUEUE_TYPE_RECURSIVE_MUTEX)

#define xSemaphoreCreateRecursiveMutexStatic(pxMutexBuffer) \
  xQueueCreateMutexStatic(queueQUEUE_TYPE_RECURSIVE_MUTEX, (pxMutexBuffer))

#define xSemaphoreTake(xSemaphore, xBlockTime) \
  xQueueSemaphoreTake((xSemaphore), (xBlockTime))

#define xSemaphoreTakeFromISR(xSemaphore, pxHigherPriorityTaskWoken) \
  xQueueReceiveFromISR((xSemaphore), NULL, (pxHigherPriorityTaskWoken))

#define xSemaphoreTakeRecursive(xMutex, xBlockTime) \
  xQueueTakeMutexRecursive((xMutex), (xBlockTime))

#define xSemaphoreGive(xSemaphore) \
  xQueueGenericSend((xSemaphore), NULL, (TickType_t)0, queueSEND_TO_BACK)

#define xSemaphoreGiveFromISR(xSemaphore, pxHigherPriorityTaskWoken) \
  xQueueGenericSendFromISR((xSemaphore), NULL, \
                           (pxHigherPriorityTaskWoken), queueSEND_TO_BACK)

#define xSemaphoreGiveRecursive(xMutex) xQueueGiveMutexRecursive((xMutex))

#define xSemaphoreGetMutexHolder(xSemaphore) xQueueGetMutexHolder((xSemaphore))
#define xSemaphoreGetMutexHolderFromISR(xSemaphore) \
  xQueueGetMutexHolderFromISR((xSemaphore))
#define uxSemaphoreGetCount(xSemaphore) uxQueueMessagesWaiting((xSemaphore))
#define vSemaphoreDelete(xSemaphore) vQueueDelete((xSemaphore))

#ifdef __cplusplus
}
#endif

#endif /* SEMPHR_H */

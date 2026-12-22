#ifndef STREAM_BUFFER_H
#define STREAM_BUFFER_H

#include "FreeRTOS.h"

#ifdef __cplusplus
extern "C" {
#endif

struct StreamBufferDef_t;
typedef struct StreamBufferDef_t *StreamBufferHandle_t;

typedef struct xSTATIC_STREAM_BUFFER {
  uint32_t uxDummy[10];
} StaticStreamBuffer_t;

StreamBufferHandle_t xStreamBufferGenericCreate(size_t xBufferSizeBytes,
                                                size_t xTriggerLevelBytes,
                                                BaseType_t xIsMessageBuffer);

StreamBufferHandle_t xStreamBufferGenericCreateStatic(
    size_t xBufferSizeBytes, size_t xTriggerLevelBytes,
    BaseType_t xIsMessageBuffer, uint8_t *pucStreamBufferStorageArea,
    StaticStreamBuffer_t *pxStaticStreamBuffer);

void vStreamBufferDelete(StreamBufferHandle_t xStreamBuffer);

size_t xStreamBufferSend(StreamBufferHandle_t xStreamBuffer,
                         const void *pvTxData, size_t xDataLengthBytes,
                         TickType_t xTicksToWait);

size_t xStreamBufferSendFromISR(StreamBufferHandle_t xStreamBuffer,
                                const void *pvTxData, size_t xDataLengthBytes,
                                BaseType_t *pxHigherPriorityTaskWoken);

size_t xStreamBufferReceive(StreamBufferHandle_t xStreamBuffer,
                            void *pvRxData, size_t xBufferLengthBytes,
                            TickType_t xTicksToWait);

size_t xStreamBufferReceiveFromISR(StreamBufferHandle_t xStreamBuffer,
                                   void *pvRxData, size_t xBufferLengthBytes,
                                   BaseType_t *pxHigherPriorityTaskWoken);

BaseType_t xStreamBufferReset(StreamBufferHandle_t xStreamBuffer);
size_t xStreamBufferBytesAvailable(StreamBufferHandle_t xStreamBuffer);
size_t xStreamBufferSpacesAvailable(StreamBufferHandle_t xStreamBuffer);
BaseType_t xStreamBufferSetTriggerLevel(StreamBufferHandle_t xStreamBuffer,
                                        size_t xTriggerLevel);
BaseType_t xStreamBufferIsEmpty(StreamBufferHandle_t xStreamBuffer);
BaseType_t xStreamBufferIsFull(StreamBufferHandle_t xStreamBuffer);

#define xStreamBufferCreate(xBufferSizeBytes, xTriggerLevelBytes)              \
  xStreamBufferGenericCreate((xBufferSizeBytes), (xTriggerLevelBytes), pdFALSE)

#define xStreamBufferCreateStatic(xBufferSizeBytes, xTriggerLevelBytes,        \
                                  pucStreamBufferStorageArea,                  \
                                  pxStaticStreamBuffer)                        \
  xStreamBufferGenericCreateStatic(                                            \
      (xBufferSizeBytes), (xTriggerLevelBytes), pdFALSE,                       \
      (pucStreamBufferStorageArea), (pxStaticStreamBuffer))

#ifdef __cplusplus
}
#endif

#endif /* STREAM_BUFFER_H */

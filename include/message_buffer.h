#ifndef MESSAGE_BUFFER_H
#define MESSAGE_BUFFER_H

#include "stream_buffer.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef StreamBufferHandle_t MessageBufferHandle_t;
typedef StaticStreamBuffer_t StaticMessageBuffer_t;

#define xMessageBufferCreate(xBufferSizeBytes)                                 \
  xStreamBufferGenericCreate((xBufferSizeBytes), (size_t)1, pdTRUE)

#define xMessageBufferCreateStatic(xBufferSizeBytes,                           \
                                   pucMessageBufferStorageArea,                \
                                   pxStaticMessageBuffer)                      \
  xStreamBufferGenericCreateStatic(                                            \
      (xBufferSizeBytes), (size_t)1, pdTRUE, (pucMessageBufferStorageArea),    \
      (pxStaticMessageBuffer))

#define xMessageBufferSend(xMessageBuffer, pvTxData, xDataLengthBytes,         \
                           xTicksToWait)                                       \
  xStreamBufferSend((xMessageBuffer), (pvTxData), (xDataLengthBytes),          \
                    (xTicksToWait))

#define xMessageBufferSendFromISR(xMessageBuffer, pvTxData, xDataLengthBytes,  \
                                  pxHigherPriorityTaskWoken)                   \
  xStreamBufferSendFromISR((xMessageBuffer), (pvTxData), (xDataLengthBytes),   \
                           (pxHigherPriorityTaskWoken))

#define xMessageBufferReceive(xMessageBuffer, pvRxData, xBufferLengthBytes,    \
                              xTicksToWait)                                    \
  xStreamBufferReceive((xMessageBuffer), (pvRxData), (xBufferLengthBytes),     \
                       (xTicksToWait))

#define xMessageBufferReceiveFromISR(xMessageBuffer, pvRxData,                 \
                                     xBufferLengthBytes,                       \
                                     pxHigherPriorityTaskWoken)                \
  xStreamBufferReceiveFromISR((xMessageBuffer), (pvRxData),                    \
                              (xBufferLengthBytes),                            \
                              (pxHigherPriorityTaskWoken))

#define vMessageBufferDelete(xMessageBuffer)                                   \
  vStreamBufferDelete((xMessageBuffer))
#define xMessageBufferReset(xMessageBuffer) xStreamBufferReset((xMessageBuffer))
#define xMessageBufferSpacesAvailable(xMessageBuffer)                          \
  xStreamBufferSpacesAvailable((xMessageBuffer))
#define xMessageBufferIsEmpty(xMessageBuffer)                                  \
  xStreamBufferIsEmpty((xMessageBuffer))
#define xMessageBufferIsFull(xMessageBuffer)                                   \
  xStreamBufferIsFull((xMessageBuffer))

#ifdef __cplusplus
}
#endif

#endif /* MESSAGE_BUFFER_H */

#ifndef FMC_READER_BRIDGE_H
#define FMC_READER_BRIDGE_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* All numeric fields in the byte buffers are little-endian.
 * 1  bytes                         -> SHA-256 (32 bytes)
 * 2  key[16], command:u16, payload -> SDK frame
 * 3  key[16], one SDK frame        -> command:u16, payload or empty if ignored
 * 4  bytes (at most 4044)          -> complete WRITE_LZ4 payload (including
 *                                    decoded length:u16) or empty if no gain
 *                                    or too large for a single WRITE_LZ4
 * 5  baseLen:u32, base, patches    -> effective text; patches are ordered
 *                                    (byteOffset:u32, checkbox:u8) pairs
 * 6  bytes                         -> repeated (blockLen:u32, SHA-256[32])
 *
 * The caller owns both allocations. For empty input, NULL and len=0 are valid.
 * fmc_invoke borrows the input only during the call. It returns NULL on invalid
 * input or a new buffer containing length:u32 followed by that many bytes.
 * Free the input with its original length and the result with length + 4.
 * On WASM, recreate views into memory after any call that may allocate.
 */
uint8_t *fmc_alloc(uint32_t len);
void fmc_free(uint8_t *ptr, uint32_t len);
uint8_t *fmc_invoke(int32_t op, const uint8_t *bytes, uint32_t len);

#ifdef __cplusplus
}
#endif
#endif

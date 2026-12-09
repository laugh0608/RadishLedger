#ifndef RADISHLEDGER_PROBE_H
#define RADISHLEDGER_PROBE_H
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* M0 probe ABI v1。输入为调用期间借用的 UTF-8；handle 不是指针。 */
uint32_t radishledger_probe_abi(void);
uint64_t radishledger_probe_run(const uint8_t *input, size_t length);
uint64_t radishledger_probe_library_path(void);
/* M0 故障实验 JSON；与 run 相同的 UTF-8 长度 / 结果所有权约束。 */
uint64_t radishledger_probe_validate(const uint8_t *input, size_t length);
int32_t radishledger_probe_buffer_count(void);
size_t radishledger_probe_buffer_len(uint64_t handle);
/* 容量不足不写入，返回 0；成功返回完整长度。 */
size_t radishledger_probe_buffer_copy(uint64_t handle, uint8_t *output, size_t capacity);
/* 成功释放返回 1；未知 / 已释放 handle 返回 0。 */
int32_t radishledger_probe_buffer_free(uint64_t handle);

/* metadata <= 4096 bytes。普通动作的 secret <= 1104 bytes；CSV 预览和计划登记按动作限长。
 * CSV 的文件与映射经同一内存通道传输，核心按动作核对 1 MiB 文件、32 KiB 预览映射或 44 KiB 导入计划，以及独立的认证材料。
 * output 必须至少 128 bytes，written 为实际秘密长度；全部内存独立且调用期间有效。
 * 返回的普通 handle 只含非秘密 JSON。调用方清理输入 / 输出秘密缓冲区。
 */
uint64_t radishledger_bootstrap_execute(const uint8_t *metadata, size_t metadata_length,
    const uint8_t *secret, size_t secret_length, uint8_t *output, size_t capacity,
    size_t *written);

#ifdef __cplusplus
}
#endif
#endif

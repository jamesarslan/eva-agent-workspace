# eva-machines

Rust port of the SSH machine handling from the Python workbench (`machines.py` and the Windows PowerShell helpers from `remote_win.py`).

## What is implemented

- **Saved computers & identities**: target validation (`target`), deterministic SHA-256 IDs (`identifier`, `link_id`), machine labels (`save`, `labels`), per-machine identity paths (`identity`), OpenSSH argument construction (`ssh_args`), idempotent Ed25519 key generation and POSIX / Windows pairing commands (`posix_pairing_line`, `win_pairing_line`), and plain-language SSH failure explanations (`explain`).
- **System detection, remote execution, and `check`**: `detect`, `system`, `systems`, `windows`, `execute`, `run` (POSIX and Windows PowerShell with one-time auto-detection fallback for unchecked Windows hosts), and `check`.
- **Loopback forwards**: `forward`, `owned_tunnel`, `disconnect`, `drop_forward`, `links`, and `free_port`, preserving the reference process-ownership rules (never terminating a process this program did not start).
- **Post-quantum key exchange**: `parse_kex_algorithm` and `is_pq_kex` parse `ssh -v` output (`kex: algorithm: ...`) and identify post-quantum hybrids (`mlkem768x25519-sha256`, `sntrup761x25519-sha512`). `check` reports `kex_algorithm` and `pq_kex`. Per-machine `require_pq_kex` (default `false`) enforces `-o KexAlgorithms=mlkem768x25519-sha256,sntrup761x25519-sha512` on every `ssh` invocation.
- **Testability**: all SSH, process, port, filesystem, and clock operations go through the `MachineHost` trait (`SystemHost` for production, fake implementations for unit tests).

## Still to port (out of scope here)

- `install` (installing engines and managed models on remote Linux/Windows machines)
- `model_files` (searching for existing model files on Windows machines)
- `logs` (fetching remote managed-node logs)
- `_windows_plan` and `_plan_summary` (catalog-based Windows GPU model selection)
- Higher-level endpoint/account integration (`discover`, `attach`, `ensure`, `detach`, `forwards`, `tunnel`, `forget`, `remove`, `unpair`, `remote_command`, `remote_session`, `dispatch`)

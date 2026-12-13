# Monitor 增强版 · Agent

**简体中文** | [English](README.en.md)

[monitor-probe/agent](https://github.com/monitor-probe/agent) 的非官方分支。它在官方 Linux agent 之外，
另外发布两个增强版：

- **Windows agent：** 原生 Windows x86-64 版本。
- **Linux 增强版：** 官方 agent 加上可选的监听端口采集，由维护者离线签名。

**官方 Linux agent 不受影响。** 本仓库不重新构建、不重新发布官方 agent。用官方 `install.sh`
安装的节点仍然运行官方 agent，不具备增强版的任何额外能力。

本仓库与上游项目及其作者没有隶属关系，也未获其背书。问题请在本仓库反馈，不要提交到上游。

## 与上游的关系

- **上游项目：** [monitor-probe/agent](https://github.com/monitor-probe/agent)，作者 stqfdyr，MIT 许可；
  配套的 hub 是 [monitor-probe/monitor](https://github.com/monitor-probe/monitor)。
- **基于官方正式版构建。** 通信协议、TLS、认证、重连、上报字段和 TCP 探测都沿用上游代码。增强版的代码放在单独的文件中
  （`src/windows/`、`src/exposure/`、`src/custom/`）。
- **默认构建与上游行为相同。** 不带 feature 的 `cargo build` 得到的是与官方等价的 Linux agent。
- **配套 hub：** [AlanWalkBill123/monitor](https://github.com/AlanWalkBill123/monitor) 的增强版提供这些
  agent 的安装、更新命令和监听端口页面。

## 当前版本

| 项目 | 版本 |
|---|---|
| 上游基线 | [monitor-probe/agent v1.3.1](https://github.com/monitor-probe/agent/releases/tag/v1.3.1)（`9f632a5`，记录在 [`custom/UPSTREAM`](custom/UPSTREAM)） |
| Windows agent | [`custom-v1.3.1.1`](https://github.com/AlanWalkBill123/agent/releases/tag/custom-v1.3.1.1)，上报版本 `1.3.1.1` |
| Linux 增强版 | [`custom-linux-v1.3.1.1`](https://github.com/AlanWalkBill123/agent/releases/tag/custom-linux-v1.3.1.1)，上报版本 `1.3.1.1`，签名密钥 `c826f2eb00a37af9` |
| 官方 Linux agent | 上游 v1.3.1，未改动 |

全部版本见 [Releases](https://github.com/AlanWalkBill123/agent/releases)，各版本说明在
[`custom/notes/`](custom/notes/)。

## 三种 agent 对照

| | 官方 Linux agent | Linux 增强版 | Windows agent |
|---|---|---|---|
| 来源 | 上游发布 | 本仓库，`custom-linux-v*` | 本仓库，`custom-v*` |
| 平台 | Linux x86_64、aarch64 | Linux x86_64、aarch64 | Windows x86-64 |
| 指标与 TCP 探测 | ✓ | ✓，与官方相同 | ✓，含义见 [WINDOWS.md](custom/WINDOWS.md) |
| 监听端口采集 | — | 可选，由节点 root 开启 | 可选，从 1.3.0.2 起，由节点管理员开启 |
| 签名与校验 | 上游 Ed25519 签名，hub 校验后中转 | 维护者离线 Ed25519 签名的 manifest，节点自行校验 | SHA-256 由 hub 固定，安装脚本校验；附构建来源证明 |
| 安装方式 | 面板「Linux」页的 `install.sh` | 面板「Linux 增强版」页，一条命令 | 面板「Windows」页，PowerShell 一行命令 |
| 运行身份 | `monitor-agent` 用户，systemd / OpenRC | 与官方相同的用户、服务与沙箱 | `NT AUTHORITY\LocalService` 服务 |
| 自动更新、远程执行 | 无 | 无 | 无 |

两个增强版都只做本机观察：上报协议、本地地址、端口和 socket 数量。它们不上报进程名、PID、用户、命令行或远端地址，
不做外部扫描。hub 不能远程开启采集。

## 支持的平台

**生产** 表示已在维护者的生产部署中验收；**CI** 表示只在自动化测试中验证过。

| 版本 | 平台 | 验证 |
|---|---|---|
| Windows agent | Windows 10 / Windows Server 2016 及以上，64 位，PowerShell 5.1 或 7 | CI：Windows Server 2025（Hyper-V）。生产：一台 VMware 上的 Windows VPS。未验证：Server 2016/2019、桌面版 Windows、物理机、其他虚拟化平台、真实 VPS 上的重启后持续运行 |
| Linux 增强版 | x86_64、aarch64，musl 静态链接；systemd 或 OpenRC | CI：Ubuntu（amd64、arm64）、Debian 13（96 MB 内存）、Alpine（OpenRC）、无特权 LXC（部分检查跳过）。一条命令安装另测了 Ubuntu 20.04、Debian 11、Ubuntu 24.04、无 `openssl` 的 Debian 12、Alpine。生产：Debian 13；一条命令安装（hub custom.11 起） |
| 官方 Linux agent | 上游支持的 Linux | 由上游负责 |

## 安装与更新

所有命令都在增强版 hub 的面板中生成：**节点 → 安装**，以及 **更新** 页。请直接复制面板中的命令，不要手工拼接。

- **Windows：** 在「Windows」页复制命令，粘贴到**以管理员身份运行**的 PowerShell 中执行。脚本校验可执行文件的
  SHA-256，安装服务，确认连上 hub 后才报告成功。更新和卸载命令分别在「更新」页和删除节点时显示。
- **Linux 增强版：** 在「Linux 增强版」页复制一条命令，以 root 运行。它只需要 curl 和标准工具，不需要 OpenSSL。
  节点先校验 hub 固定的 manifest 哈希和签名，再执行下载的任何程序。这个命令信任 hub，与官方 `install.sh` 一样。
  如果不想信任 hub，可以使用面板中折叠的「独立可信安装」，用自己保存的引导脚本安装。
- **切换版本：** 同一台机器上，用「Linux」页的命令可换回官方 agent，用「Linux 增强版」页的命令可换成增强版。
  节点、token 和设置保持不变。更新命令不会切换版本。
- **回滚：** Linux 增强版保留上一个版本，执行 `install-custom.sh --rollback` 回滚，回滚时会重新校验。

详见 [`custom/LINUX.md`](custom/LINUX.md) 和 [`custom/WINDOWS.md`](custom/WINDOWS.md)。

## 与 hub 的兼容性

| Hub | Windows agent | Linux 增强版 |
|---|---|---|
| 增强版 v1.6.1-custom.1（当前） | 内置 1.3.1.1；监听端口 ✓ | 中转 1.3.1.1；一条命令安装，不需要 OpenSSL |
| 增强版 custom.13 | 内置 1.3.0.2；监听端口 ✓ | 中转 1.3.0.2；一条命令安装，不需要 OpenSSL |
| 增强版 custom.11–12 | 内置 1.3.0.2 | 中转 1.3.0.2；一条命令安装，不需要 OpenSSL |
| 增强版 custom.10 | 内置 1.3.0.2 | 中转 1.3.0.2；一条命令安装，需要 OpenSSL 3 |
| 增强版 custom.9 | 内置 1.3.0.2 | 中转 1.3.0.2；引导脚本加参数行安装 |
| 增强版 custom.8 | 内置 1.3.0.2；从此版起有监听端口页面 | 中转 1.3.0.1 |
| 增强版 custom.2–7 | 内置 1.3.0.1；没有监听端口 | — |
| 官方 hub v1.6.x | 通信协议相同，指标可以上报；没有 Windows 安装或更新命令，也不接收监听端口数据 | 作为普通 agent 上报；hub 不声明监听端口能力时，agent 不发送这类数据 |

建议 agent 与当前增强版 hub 搭配使用。hub 只内置或中转已发布、已校验的 agent。

## 发布校验

- **Windows：** release 附 `sha256sums.txt`，并有 GitHub 构建来源证明（`gh attestation verify`）。构建可复现，
  release 中的 exe 与同一提交的 CI 构建一致。
- **Linux 增强版：** 每个架构一个 manifest，用维护者的离线 Ed25519 密钥签名。release 附 `sha256sums.txt`
  和构建来源证明。公钥与指纹见 [`custom/keys/`](custom/keys/)，密钥管理见
  [`custom/KEY-CEREMONY.md`](custom/KEY-CEREMONY.md)，校验步骤见 [`custom/LINUX.md`](custom/LINUX.md)。

## 运行参数

三种 agent 的参数相同：`--server`、`--token`、`--interval`、`--iface`，也可以用对应的环境变量。
统计哪些网卡、上报哪些字段，与上游相同，见
[上游 README](https://github.com/monitor-probe/agent/blob/v1.3.1/README.md) 和
[文档站](https://monitor-document.pages.dev)。Windows 的差异见 [`custom/WINDOWS.md`](custom/WINDOWS.md)。

## 构建

需要 Rust stable。

```bash
cargo build --release                           # 与官方等价的 Linux agent
cargo build --release --features custom-linux   # Linux 增强版（正式版只由 CI 构建并离线签名）
cargo build --release --target x86_64-pc-windows-msvc   # Windows agent（在 Windows 上构建）
cargo test
```

## 文档

| 文档 | 内容 |
|---|---|
| [`custom/WINDOWS.md`](custom/WINDOWS.md) | Windows：安装、安全模型、指标差异、测试与验收 |
| [`custom/LINUX.md`](custom/LINUX.md) | Linux 增强版：信任链、安装、更新、回滚、发布 |
| [`custom/KEY-CEREMONY.md`](custom/KEY-CEREMONY.md) | 签名密钥的生成、轮换与吊销 |
| [`custom/MAINTENANCE.md`](custom/MAINTENANCE.md) | 本仓库的维护流程 |
| [Hub `custom/HANDOVER.md`](https://github.com/AlanWalkBill123/monitor/blob/custom/custom/HANDOVER.md) | 两个仓库的项目状态、遗留问题与维护日程 |
| [Hub `custom/MAINTENANCE.md`](https://github.com/AlanWalkBill123/monitor/blob/custom/custom/MAINTENANCE.md) | 两个仓库共用的维护指南 |

## 分支与版本约定

| 分支 | 用途 |
|---|---|
| `main` | 上游正式版的干净镜像，只做快进 |
| `custom` | 默认分支：增强版开发与发布 |
| `feat/*`、`fix/*` | 功能与修复，CI 通过后快进合并到 `custom` |
| `sync/<tag>-<sha>` | 上游同步工作流自动生成的集成候选 |

- Windows：tag `custom-vX.Y.Z.N`，`N` 是 `WINDOWS_REVISION`。Linux 增强版：tag `custom-linux-vX.Y.Z.N`，
  `N` 是 `LINUX_REVISION`。两个计数器互相独立，上游版本变化时都重置为 1。
- 发布只能手动进行，并需在受保护的 `release` 环境中审批。Linux 增强版分两步：先构建，离线签名后再发布。
- 本仓库从不推送上游格式的 `v*` tag，不重新签名已发布的版本，不强制推送。

## 上游同步与维护

`custom-upstream-sync` 每天检查上游有没有新的正式版。有的话，它把新版本合并到 `sync/…` 分支，并运行 Linux、Windows
和 Linux 增强版的全部测试。合并、签名和发布都需要人工完成。流程见 [`custom/MAINTENANCE.md`](custom/MAINTENANCE.md)。

## 已知限制

- 目前基于上游 v1.3.1。上游发布新版后，需要重新集成、测试，并发布新的 Windows 版和签名的 Linux 增强版。
- 在 systemd 缺少 CAP_SYS_ADMIN 的环境（如无特权容器）中，官方安装脚本从 v1.6.1 起省略三条 seccomp 沙箱指令，Linux 增强版沿用同一规则。
- 监听端口只是本机观察，不代表公网可达，也不代表不可达。
- Windows 平台尚未验证的环境见上方表格。

## 许可与致谢

- 以 [MIT 许可](LICENSE) 发布，保留上游原有的版权声明（Copyright (c) 2026 stqfdyr）。
- 感谢 [monitor-probe](https://github.com/monitor-probe) 项目及作者 stqfdyr。
- `src/windows/collect.rs` 的部分代码改编自 [monitor-agent-win](https://github.com/Yeqingky/monitor-agent-win)（MIT），
  见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

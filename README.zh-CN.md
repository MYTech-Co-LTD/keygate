# KeyGate

[English](README.md) · [输入格式](docs/preview.md) · [架构设计](docs/superpowers/specs/2026-12-30-keygate-design.md) · [安全说明](SECURITY.md)

KeyGate 帮你在接触真实凭证之前，检查编程 Agent 提出的 GitHub Actions Secret 配置请求。它会按本地策略核对模拟调用者、密钥引用、版本和目标位置。

> [!IMPORTANT]
> 当前版本只做离线模拟。请仅使用虚构数据。它还没有密钥库、真实身份验证、GitHub 写入或浏览器控制功能。匹配成功不能作为执行授权。

## 快速体验

安装稳定版 Rust 和 Cargo。首次构建可能需要下载 [Cargo.lock](Cargo.lock) 锁定的依赖。构建完成后，运行程序无需联网或登录 GitHub。

```sh
cargo build --locked
./target/debug/keygate preview --policy examples/policy.json < examples/repository.json
```

```json
{"mode":"preview","decision":"match"}
```

[示例策略](examples/policy.json)为同一个调用者、同一版密钥引用和同一个目标变量名设置了两条规则。只改变投递位置，结果就不同。

| 请求样例 | 目标 | 结果 | 退出码 |
| --- | --- | --- | --- |
| [repository.json](examples/repository.json) | 仓库级 Secret | `match`，规则匹配 | 0 |
| [environment.json](examples/environment.json) | `staging` 环境 | `review`，需要独立审批 | 2 |
| [denied.json](examples/denied.json) | `production` 环境 | `deny`，没有适用规则 | 3 |
| 空对象 `{}` | 信息不完整 | `invalid`，输入无效 | 4 |

```sh
./target/debug/keygate preview --policy examples/policy.json < examples/environment.json
```

第二条命令按预期以状态码 2 退出。程序只返回一行固定格式的 JSON，不在结果里回显请求字段、文件路径或解析错误。

## 安全边界

仓库级和环境级 Secret 即使同名，能使用它们的工作流也可能不同。预览器要求目标仓库、作用域和环境精确匹配。输入格式与长度限制见[预览协议](docs/preview.md)。

本地策略文件中的身份是模拟数据。能改文件的人也能改变模拟结果。**请勿把本命令的结果直接用作生产操作的授权凭据。**

## 验证一次性审批规则

上面的环境示例返回 `review`。想了解后续审批如何生效，可以运行 Rust 测试中的模拟场景。

```sh
cargo test --locked --lib approval::
```

其中一项测试让 16 个线程争用同一份审批，只有一个能开始模拟操作。另一项模拟回执丢失，核对原操作的结果前不能重试。这些[测试](docs/testing-handbook.md#one-time-approval)只在单个会话的内存中运行，重启后状态丢失。CLI 没有新增审批命令，也不能授予实际执行权限。

## 路线图

1. **当前** — 离线预览 GitHub Actions 仓库级与环境级 Secret 的投递规则，在测试中验证一次性审批。
2. **下一步** — 隔离本地执行器与 Agent 可修改的代码，设计设备注册、恢复和审批流程。
3. **后续** — 用专用测试仓库验证真实投递，再推进受限 MCP 工具、指定网站的浏览器适配器和企业自托管执行器。

各阶段的验收条件见[离线预览](https://github.com/MYTech-Co-LTD/keygate/milestone/1)、[一次性审批](https://github.com/MYTech-Co-LTD/keygate/milestone/2)和[架构设计](docs/superpowers/specs/2026-12-30-keygate-design.md)。

欢迎[参与贡献](CONTRIBUTING.md)。安全问题请通过[私密报告入口](https://github.com/MYTech-Co-LTD/keygate/security/advisories/new)提交。项目采用 [Apache-2.0](LICENSE) 协议。

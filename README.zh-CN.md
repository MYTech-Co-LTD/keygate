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
cargo test --locked --lib approval::tests::
```

其中一项测试让 16 个线程争用同一份审批，只有一个能开始模拟操作。另一项模拟回执丢失，核对原操作的结果前不能重试。这些[测试](docs/testing-handbook.md#one-time-approval)只在单个会话的内存中运行，重启后状态丢失。CLI 没有新增审批命令，也不能授予实际执行权限。

## 模拟投递中断

```sh
cargo test --locked --lib approval::recovery::
```

[首批七项测试](docs/testing-handbook.md#first-seven-m4-scenarios)包含一个容易误判的场景。接收方写入了一次，但回复丢失。模拟重启后，执行器看到的记录与发送前中断时相同，因此保留目标占用，拒绝重试。

[独立确认中断测试](docs/testing-handbook.md#interrupted-confirmations)检查停写范围。执行器无法核实记录是否最新时，即使换个目标也不能发起写入。迟到的旧确认不能让执行器公布结果。

[两项回退测试](docs/testing-handbook.md#missing-and-rolled-back-records)说明了为什么两份记录一致仍有风险。如果它们都恢复到了写入前的版本，就会一起漏掉这笔写入。缺少独立的最新证明时，执行器必须停写。

[两项复核测试](docs/testing-handbook.md#independent-reconciliation)检查何时可以解除目标占用。仅凭同名记录、时间戳或新批准，目标仍然锁定。复核人须持有当前权限，能核实原尝试的结果，并证明相关写入均已结束。旧回复不能替新的尝试结案。

[两项升级与重装测试](docs/testing-handbook.md#upgrades-uninstall-and-reinstall)检查升级或重装前必须证明什么。驱动确认注册有效、此前实例不能再发送、记录最新之前，新实例不会运行。已停止的实例不能恢复，之后的注册也无法让旧材料续发。迁移中断，或重装时缺少原有历史，执行器保持停写，未决目标仍被占用。

[两项交出测试](docs/testing-handbook.md#invalidation-and-verified-restore)检查出问题之后还能发送什么。取材后发现失效，不会交出。失联后目标仍被占用。核清后恢复时，旧许可一条也发不出去，新审批只发送一次。

[样例重放与步骤顺序测试](docs/testing-handbook.md#sample-replay-and-step-order)为命令行留下验收记录，并检查确认能否推进错误的步骤。四类离线样例各返回一行固定输出。提前、重复或迟到的步骤不会推进写入。

[两项租户测试](docs/testing-handbook.md#renamed-requests-and-another-tenant)为同一份记录引入第二个租户。实例只看到本租户与本项目的记录。他租户的未决占用阻挡同一位置的新申请，答复与其它不合格申请相同。换名或换项目、换租户都不解除占用。

其中 20 项测试在内存中运行，1 项重放命令行，未验证真实存储、重启、复核人身份、注册状态或取证机制。

## 运行 macOS 隔离实验

在可信的代码副本中，使用已安装 Rust、rustfmt 和 Python 3 的普通 macOS 账号运行以下命令。

```sh
/usr/bin/python3 -I tests/macos/run.py
```

两个受限测试进程只交换一次请求和回执。只有执行器能把本次生成的合成数据复制到指定的私有文件。测试程序核对实际内容、验证异常请求会被拒绝，最后清理临时目录。无需管理员权限或任何真实凭证。[测试手册](docs/testing-handbook.md#macos-process-isolation)介绍了 CI 中的跨系统用户测试及实验局限。

## 路线图

1. **当前** — 离线预览 GitHub Actions Secret 的投递规则，在测试中验证一次性审批、中断恢复和 macOS 进程隔离。
2. **下一步** — 逐项验证[个人 Mac 执行器设计](docs/superpowers/specs/2026-12-30-personal-mac-executor.zh-CN.md)剩余的 17 项条件，包括审批人身份、跨租户隔离和升级中断后的恢复。
3. **后续** — 用专用测试仓库验证真实投递，再推进受限 MCP 工具、指定网站的浏览器适配器和企业自托管执行器。

各阶段的验收条件见[项目里程碑](https://github.com/MYTech-Co-LTD/keygate/milestones)和[架构设计](docs/superpowers/specs/2026-12-30-keygate-design.md)。

欢迎[参与贡献](CONTRIBUTING.md)。安全问题请通过[私密报告入口](https://github.com/MYTech-Co-LTD/keygate/security/advisories/new)提交。项目采用 [Apache-2.0](LICENSE) 协议。

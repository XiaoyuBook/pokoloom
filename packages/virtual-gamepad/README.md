# 虚拟手柄

用鼠标、触屏或键盘操作 Switch 2 的 React 组件。目前只在模拟设备上验证过，还没有接入真实设备。

## 开发

需要 Node 22。

```bash
npm ci
npm run dev        # 演示页，使用模拟设备，不打开串口
npm run typecheck
npm test
npm run build      # 输出 dist/
```

属性测试失败时会打印 `seed` 和 `path`，这样重放：

```bash
FC_SEED=<seed> FC_PATH=<path> npm test -- -t "<用例名>"
```

## 接入

```tsx
import { GamepadSession, VirtualGamepad } from "@pokoloom/virtual-gamepad";
import "@pokoloom/virtual-gamepad/style.css";

// 应用启动时创建一次。切换页面只卸载组件，不销毁会话，设备保持连接。
const session = new GamepadSession(client);

<VirtualGamepad session={session} settings={settings} onSettingsChange={save} />;
```

- `client` 实现 `ControllerClient`，约定写在 `src/client.ts`。模拟实现 `@pokoloom/virtual-gamepad/mock` 可作参照。
- `settings` 由宿主保存，读回时先经过 `parseSettings`。
- 其他页面上的急停按钮也调用 `session.emergencyStop()`，按钮状态和结果的措辞取自 `describeStopButton`、`describeStop`。宿主的急停和结果常驻可见时，给组件传 `hostStop`，避免同屏出现两份。
- `screen` 是显示在两侧手柄之间的主机画面，由宿主提供，不传时布局不变。`emphasis` 决定画面和手柄谁占更大的地方。`screenDraggable` 说明此刻有没有画面可以拖动：为 true 时，鼠标模式下在画面上拖动等同于位移区，画面里的按钮和选择框不受影响；否则仍显示位移区。
- 用 `file:` 引用本包时，先在这里执行 `npm run build`，并在宿主的 Vite 配置里设置 `resolve.dedupe: ["react", "react-dom"]`。

## 前端与 Rust 的责任

前端随时可能卡死、刷新或被系统降频，因此**松键不能只靠前端**。

| 事项 | 前端 | Rust |
| --- | --- | --- |
| 连接 | 请求连接、切换模式、断开 | 持有连接。界面切页、最小化、失焦或崩溃都不断开 |
| 输入 | 任何变化都提交完整快照，携带凭据与可见状态。有输入时每 100 ms（`HEARTBEAT_MS`）重发 | 只接受当前代数、当前凭据、序号更大的快照，整体覆盖旧输入 |
| 对设备续期 | 不参与 | 按设备要求续发（TwinJoy 的 `D` 指令 150 ms 过期） |
| 未锁定的按键 | 失焦、隐藏、指针取消、卸载时立即松开 | 超过 500 ms（`INPUT_TTL_MS`）没有新快照就松开并让摇杆归中 |
| 锁定的按键 | 计时并到时松开；是否生效以 `locks` 为准 | 收到时自行计算截止时间并到时松开，不依赖续发。同一编号只能缩短，最长 10 分钟（`MAX_LOCK_MS`） |
| 短按 | 按下和松开各提交一份快照，不合并 | 保证每次按下至少保持 2 个报告周期，否则主机可能看不到 |
| 鼠标位移 | 提交本代累计值；接管时按 `attachment.pointer` 续接 | 用累计值减去上次消费的基准，分批发送，限制单次大小 |
| 提交失败 | 清本地输入和锁定，按心跳通过 `reattach()` 换发新凭据作废旧在途包，再发中立快照，接受前不开放输入 | 原子清空输入、作废旧凭据并给出精确续接点；先判连接、操作态、凭据与序号，旧包不改变输出或续期 |
| 自动施工 / 设备操作 | 提示占用或操作中，等待恢复与中立确认 | 占用时拒绝新包并同步消费序号与位移基准，清掉手动输入与锁定；切换模式、主机操作或弹窗前先确认松键 |
| 急停 | 立即清本地输入，撤销旧连接和切模式意图，跨代禁止新输入 | 不经过普通队列，如实返回三级结果。之后须重新连接 |
| 断线、重新连接 | 清除锁定，不恢复旧按键 | 代数递增，新连接从中立开始 |

- `connect(mode)` 只在**本次调用**建立并发布指定模式的新代 `connected` 后成功返回。失败、取消、被覆盖都必须抛错；仅受理连接请求不算成功。急停结束后，用户须显式重连，且该代中立快照已被接受，才能恢复手动输入。两项完成顺序不限。重连不授权恢复自动施工。
- 续接统一由后端原子发放 `attachment: { id, seq, lockId, pointer }`。先拒绝非当前连接（`notConnected`）、操作/弹窗封锁（`operating`）、已作废凭据（`detached`），再拒绝 `seq <= 已消费上界`（`stale`）。只有更新的序号才判断占用；即使返回 `busy` 也要推进上界与位移基准，避免迟到的旧锁复活。
- 提交失败或占用恢复时，前端调用 `reattach()` 向后端申请新凭据。后端在同一把锁内清空输入、作废旧凭据并返回当下精确的 `{ seq, lockId, pointer }`，旧凭据的在途位移包随后一律被 `detached` 拒绝，因此恢复中立快照不会引起光标回跳。
- 任一侧手柄与主机断开或重新连上时，后端同样清空输入并作废旧凭据，界面清空按住和锁定后重新接管。
- 本地清空只改变输入意图。控制端接收（`accepted`）、串口写出（`hostWritten`）、固件处理（`firmwareProcessed`）都不等于游戏画面确认（`WorldConfirmed`）。急停异常或超时按 `unconfirmed` 提示，不能据此断言设备已松键。

手动输入允许的按键比自动施工多。Rust 端应为它单独设通道，不能放宽 `input_port` 的自动化白名单。

## 已知限制

- 会话销毁时若仍在等待中立确认，会在停表前再尝试清空后端输入，不等于设备已松键。
- 位移区和画面只响应拖动，不捕获系统鼠标，拖动的位置也不对应游戏指针的位置。拖动的同时要按键，请用键盘、触屏或先锁定。
- 方向键上下或左右同时按住时互相抵消。
- 握把背键 GL、GR 和陀螺仪没有提供。

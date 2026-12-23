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
- 其他页面上的急停按钮也调用 `session.emergencyStop()`，结果从 `session.getView().stop` 读取。
- 用 `file:` 引用本包时，先在这里执行 `npm run build`，并在宿主的 Vite 配置里设置 `resolve.dedupe: ["react", "react-dom"]`。

## 前端与 Rust 的责任

前端随时可能卡死、刷新或被系统降频，因此**松键不能只靠前端**。

| 事项 | 前端 | Rust |
| --- | --- | --- |
| 连接 | 请求连接、断开 | 持有连接。界面切页、最小化、失焦或崩溃都不断开 |
| 输入 | 任何变化都提交完整快照。有输入时每 100 ms（`HEARTBEAT_MS`）重发 | 只接受当前代数、序号更大的快照，整体覆盖旧输入 |
| 对设备续期 | 不参与 | 按设备要求续发（TwinJoy 的 `D` 指令 150 ms 过期） |
| 未锁定的按键 | 失焦、隐藏、指针取消、卸载时立即松开 | 超过 500 ms（`INPUT_TTL_MS`）没有新快照就松开并让摇杆归中 |
| 锁定的按键 | 计时并到时松开 | 收到时自行计算截止时间并到时松开，不依赖续发。同一编号只能缩短，最长 10 分钟（`MAX_LOCK_MS`） |
| 短按 | 按下和松开各提交一份快照，不合并 | 保证每次按下至少保持 2 个报告周期，否则主机可能看不到 |
| 鼠标位移 | 提交本代累计值 | 减去上次接受的值得到本次位移，分批发送，并限制单次大小 |
| 提交失败 | 清空输入和锁定，重发中立快照直到被接受 | 除 `stale` 外，拒绝快照时必须让手动输入归中 |
| 自动施工 | 显示占用提示 | 与手动输入互斥，占用时返回 `busy` |
| 急停 | 立即清空输入，本代不再提交任何按键 | 不经过普通队列，如实返回三级结果。之后须重新连接 |
| 断线、重新连接 | 清除锁定，不恢复旧按键 | 代数递增，新连接从中立开始 |

`accepted` 只表示 Rust 收下了快照，`firmwareProcessed` 只表示固件处理了松键，都不代表游戏已经收到。

手动输入允许的按键比自动施工多。Rust 端应为它单独设通道，不能放宽 `input_port` 的自动化白名单。

## 已知限制

- 切换手柄与鼠标模式需要重新连接，因为现有驱动在连接时确定模式。
- 位移区只响应拖动，不捕获系统鼠标。拖动的同时要按键，请用键盘、触屏或先锁定。
- 方向键上下或左右同时按住时互相抵消。
- 握把背键 GL、GR 和陀螺仪没有提供。

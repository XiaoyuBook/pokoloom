/**
 * 所有页面常驻。设备后端尚未接入，因此固定显示「未连接」，急停不可用。
 * 接入后须由后端状态驱动，不能只改这里的文字。
 */
export function StatusBar() {
  return (
    <header className="pl-app-bar">
      <span className="pl-app-brand">PokoLoom</span>
      <dl className="pl-app-devices" aria-label="设备状态">
        <div>
          <dt>采集画面</dt>
          <dd>未连接</dd>
        </div>
        <div>
          <dt>输入设备</dt>
          <dd>未连接</dd>
        </div>
      </dl>
      <button type="button" className="pl-app-estop" disabled title="接入输入设备后才能使用">
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M7.5 1.5h9l6 6v9l-6 6h-9l-6-6v-9z" />
          <path d="M8 12h8" />
        </svg>
        <strong>急停</strong>
        <span>未连接</span>
      </button>
    </header>
  );
}

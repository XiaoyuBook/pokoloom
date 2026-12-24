/** 只有能输入文字的地方才需要右键菜单里的复制和粘贴。 */
const TYPING = ["text", "search", "url", "tel", "email", "password", "number"];

/** 右键菜单里的「打印」会弹出模态框，挡住急停，所以其他地方一律不弹。 */
export function limitContextMenu(event: Event): void {
  const field = (event.target as Element).closest("input, textarea");
  const typing = field instanceof HTMLInputElement ? TYPING.includes(field.type) : field !== null;
  if (!typing) event.preventDefault();
}

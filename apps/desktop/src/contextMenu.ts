/** 能输入文字的输入框类型。 */
const TYPING = ["text", "search", "url", "tel", "email", "password", "number"];

/** 在这里可以输入文字。 */
export function isTextField(target: EventTarget | null): boolean {
  const field = (target as Element).closest?.("input, textarea");
  return field instanceof HTMLInputElement ? TYPING.includes(field.type) : field !== null && field !== undefined;
}

/**
 * 右键菜单里的「打印」会弹出模态框，挡住急停，所以一律不弹。
 * 只有能输入文字的地方才需要菜单里的复制和粘贴。
 */
export function limitContextMenu(event: Event): void {
  if (!isTextField(event.target)) event.preventDefault();
}

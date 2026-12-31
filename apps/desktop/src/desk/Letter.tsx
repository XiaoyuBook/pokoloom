import { Icon } from "@pokoloom/island-editor/paper";
import { useEffect, useId, useRef, useState } from "react";
import type { KeyboardEvent, ReactNode } from "react";
import { TONES } from "./papers";
import type { TicketId } from "./papers";

interface LetterProps {
  /** 从哪枚票签后面抽出来的。 */
  from: TicketId;
  title: ReactNode;
  /** 封面上标题下面的内容。 */
  cover?: ReactNode;
  /** 大信纸：铺开平面图、长列表这类东西。 */
  wide?: boolean;
  /** 固定高度。信纸从底边往上长，内容忽多忽少时，选项会从鼠标底下跑开。 */
  steady?: boolean;
  onClose: () => void;
  /** 一折一件事，每折用 `Fold`。 */
  children: ReactNode;
}

/** 从票签后面抽出来的信纸。不挡别的操作，Esc 或「收起」关掉，焦点回到打开它的地方。 */
export function Letter({ from, title, cover, wide = false, steady = false, onClose, children }: LetterProps) {
  const id = useId();
  const paper = useRef<HTMLElement>(null);
  const [opener] = useState(() => document.activeElement);
  const close = useRef(onClose);
  close.current = onClose;

  useEffect(() => {
    const element = paper.current!;
    // 里面有自动取得焦点的输入框时，不抢。
    if (!element.contains(document.activeElement)) element.focus({ preventScroll: true });
    // 焦点在信纸外面时，Esc 也先收信纸，不会顺带退出地块。
    // 听的是 document：信纸里正在等按键、正在确认的，都听着 window，先轮到它们。
    const onEscape = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape" || event.repeat || element.contains(event.target as Node)) return;
      if (element.closest("[inert]")) return;
      event.preventDefault();
      event.stopPropagation();
      close.current();
    };
    document.addEventListener("keydown", onEscape, true);
    return () => {
      document.removeEventListener("keydown", onEscape, true);
      const { activeElement } = document;
      const idle = activeElement === null || activeElement === document.body || element.contains(activeElement);
      if (!idle) return;
      // 从另一张信纸翻过来的，那张已经收走，焦点就回到票签上。
      const back = opener?.isConnected && opener !== document.body ? opener : document.querySelector(`[data-ticket="${from}"]`);
      if (back instanceof HTMLElement) back.focus({ preventScroll: true });
    };
  }, [opener, from]);

  // 刚按过的按钮常常停用，或者随内容一起换掉。焦点留在信纸上，键盘才能从这里接着走。
  const inside = useRef(false);
  useEffect(() => {
    const element = paper.current!;
    const watch = new MutationObserver(() => {
      const { activeElement } = document;
      if (inside.current && (activeElement === null || activeElement === document.body)) element.focus({ preventScroll: true });
    });
    watch.observe(element, { childList: true, subtree: true });
    return () => watch.disconnect();
  }, []);

  // 里面的东西先处理：正在等按键、正在确认时，Esc 只取消那一件事，按住不放也一样。
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || event.repeat || event.defaultPrevented) return;
    event.stopPropagation();
    onClose();
  };
  return (
    <section
      ref={paper}
      className="pl-app-letter pl-letter"
      data-wide={wide || undefined}
      data-steady={steady || undefined}
      role="dialog"
      aria-labelledby={id}
      tabIndex={-1}
      onKeyDown={onKeyDown}
      onFocus={() => {
        inside.current = true;
      }}
      // 焦点所在的按钮被拿掉时，React 不报告失去焦点；报告了的，是按钮停用了，或者用户自己移走的。
      onBlur={({ target }) => {
        inside.current = false;
        if (target.matches(":disabled")) paper.current!.focus({ preventScroll: true });
      }}
    >
      <header className="pl-fold pl-app-letter-cover" data-tone={TONES[from]}>
        <div>
          <h2 id={id}>{title}</h2>
          <button type="button" className="pl-app-letter-close" title="收起（Esc）" onClick={onClose}>
            <Icon name="fold" />
            收起
          </button>
        </div>
        {cover}
      </header>
      <div className="pl-app-letter-body">{children}</div>
    </section>
  );
}

interface FoldProps {
  /** 这一折说的是什么。 */
  title?: ReactNode;
  children: ReactNode;
}
export function Fold({ title, children }: FoldProps) {
  return (
    <section className="pl-fold">
      {title && <h3>{title}</h3>}
      {children}
    </section>
  );
}

interface StripProps<T extends string> {
  label: string;
  value: T | null;
  options: readonly (readonly [T, string])[];
  disabled?: (value: T) => boolean;
  onChange: (value: T) => void;
}

/** 几选一，像连着的一排邮票。 */
export function Strip<T extends string>({ label, value, options, disabled, onChange }: StripProps<T>) {
  return (
    <div className="pl-strip" role="group" aria-label={label}>
      {options.map(([option, text]) => (
        <button
          key={option}
          type="button"
          aria-pressed={option === value}
          disabled={disabled?.(option)}
          onClick={() => onChange(option)}
        >
          {text}
        </button>
      ))}
    </div>
  );
}

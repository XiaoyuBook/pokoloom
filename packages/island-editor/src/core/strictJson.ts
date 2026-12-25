/**
 * Parse JSON after checking object keys that JSON.parse would otherwise
 * overwrite. The native parser still owns JSON syntax validation; this
 * scanner only walks the already-valid text with an explicit stack.
 */
export function parseStrictJson<T = unknown>(
  source: string,
  fail: (message: string) => Error,
  options: { strictIntegers?: boolean } = {},
): T {
  const text = source.replace(/^\uFEFF/, "");
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw fail("不是有效的 JSON");
  }

  type Frame =
    | { kind: "object"; state: "key" | "colon" | "value" | "comma"; keys: Set<string> }
    | { kind: "array"; state: "value" | "comma" };
  const stack: Frame[] = [];
  let index = 0;
  let rootDone = false;

  const whitespace = () => {
    while (/\s/u.test(text[index] ?? "")) index++;
  };
  const stringToken = (): string => {
    const start = index;
    index++;
    while (index < text.length) {
      const char = text[index++];
      if (char === "\\") index++;
      else if (char === '"') break;
    }
    return text.slice(start, index);
  };
  const complete = () => {
    const parent = stack.at(-1);
    if (!parent) {
      rootDone = true;
      return;
    }
    parent.state = "comma";
  };
  const startValue = () => {
    const char = text[index];
    if (char === "{") {
      index++;
      stack.push({ kind: "object", state: "key", keys: new Set() });
      return;
    }
    if (char === "[") {
      index++;
      stack.push({ kind: "array", state: "value" });
      return;
    }
    if (char === '"') {
      stringToken();
      complete();
      return;
    }
    const start = index;
    while (index < text.length && !/[\s,\]}]/u.test(text[index]!)) index++;
    const token = text.slice(start, index);
    if (options.strictIntegers && (token[0] === "-" || /[0-9]/u.test(token[0] ?? ""))) {
      if (!/^(?:0|-?[1-9]\d*)$/u.test(token)) throw fail("蓝图数字必须是规范整数");
    }
    complete();
  };

  while (index < text.length) {
    whitespace();
    if (index >= text.length) break;
    const frame = stack.at(-1);
    if (!frame) {
      if (rootDone) throw fail("JSON 末尾存在多余内容");
      startValue();
      continue;
    }
    if (frame.kind === "object") {
      if (frame.state === "key") {
        if (text[index] === "}") {
          index++;
          stack.pop();
          complete();
          continue;
        }
        const token = stringToken();
        const key = JSON.parse(token) as string;
        if (key === "") throw fail("对象键不能为空");
        if (frame.keys.has(key)) throw fail("对象键重复：" + key);
        frame.keys.add(key);
        frame.state = "colon";
        continue;
      }
      if (frame.state === "colon") {
        index++;
        frame.state = "value";
        continue;
      }
      if (frame.state === "value") {
        startValue();
        continue;
      }
      if (text[index] === ",") {
        index++;
        frame.state = "key";
      } else {
        index++;
        stack.pop();
        complete();
      }
      continue;
    }
    if (frame.state === "value") {
      if (text[index] === "]") {
        index++;
        stack.pop();
        complete();
      } else {
        startValue();
      }
      continue;
    }
    if (text[index] === ",") {
      index++;
      frame.state = "value";
    } else {
      index++;
      stack.pop();
      complete();
    }
  }
  return value as T;
}

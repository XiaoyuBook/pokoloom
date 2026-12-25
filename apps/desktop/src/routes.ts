import { useEffect, useState } from "react";

/** 页面清单。导航和首页的功能一览都从这里取。 */
export const ROUTES = [
  { id: "home", title: "首页", ready: true, summary: "" },
  { id: "island", title: "岛屿沙盘", ready: true, summary: "在三维沙盘上编辑蓝图并保存，现场核对仍在开发" },
  { id: "blueprints", title: "蓝图仓库", ready: true, summary: "打开蓝图，查看平面图、材料数量和校验错误" },
  { id: "build", title: "自动建造", ready: false, summary: "按确认后的蓝图逐格施工，并核对画面" },
  { id: "materials", title: "素材与背包", ready: true, summary: "打开素材目录并查找条目，背包盘点仍在开发" },
  { id: "gamepad", title: "虚拟手柄", ready: true, summary: "连接 TwinJoy 或模拟设备，用键盘、鼠标或触屏手动操作主机" },
  { id: "settings", title: "设备与设置", ready: true, summary: "切换主题，采集画面仍在开发" },
] as const;

export type RouteId = (typeof ROUTES)[number]["id"];

export const href = (id: RouteId): string => `#/${id}`;

export function parseRoute(hash: string): RouteId {
  return ROUTES.find((route) => href(route.id) === hash)?.id ?? "home";
}

export function useRoute(): RouteId {
  const [route, setRoute] = useState(() => parseRoute(location.hash));
  useEffect(() => {
    const update = () => setRoute(parseRoute(location.hash));
    addEventListener("hashchange", update);
    return () => removeEventListener("hashchange", update);
  }, []);
  return route;
}

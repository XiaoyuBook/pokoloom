import type { GamepadSession } from "@pokoloom/virtual-gamepad";
import { useEffect, useRef } from "react";
import type { ReactNode, SyntheticEvent } from "react";
import type { CaptureController, DeviceController, PadController } from "./api";
import { StatusBar, StopResultBanner } from "./components/StatusBar";
import { UnsavedDialog } from "./components/UnsavedDialog";
import { isTextField } from "./contextMenu";
import { BlueprintsPage } from "./pages/BlueprintsPage";
import { BuildPage } from "./pages/BuildPage";
import { GamepadPage } from "./pages/GamepadPage";
import { HomePage } from "./pages/HomePage";
import { IslandPage } from "./pages/IslandPage";
import { MaterialsPage } from "./pages/MaterialsPage";
import { SettingsPage } from "./pages/SettingsPage";
import { ROUTES, href, useRoute } from "./routes";
import type { RouteId } from "./routes";
import { useTheme } from "./theme";
import { useWorkspace } from "./useWorkspace";

interface Props {
  gamepad: GamepadSession;
  /** 选择设备用。测试里只给会话时不能选择。 */
  devices?: DeviceController | undefined;
  pad: PadController;
  capture: CaptureController;
}

export function App({ gamepad, devices, pad, capture }: Props) {
  const route = useRoute();
  const files = useWorkspace();
  const [theme, setTheme] = useTheme();
  const title = ROUTES.find((r) => r.id === route)!.title;

  // 换页后把焦点移到标题，读屏和键盘用户从新页面开头继续。
  const heading = useRef<HTMLHeadingElement>(null);
  const shown = useRef<RouteId>(route);
  useEffect(() => {
    if (shown.current === route) return;
    shown.current = route;
    heading.current?.focus();
    scrollTo(0, 0);
  }, [route]);

  const pages: Record<RouteId, ReactNode> = {
    home: <HomePage files={files} />,
    island: <IslandPage files={files} />,
    blueprints: <BlueprintsPage files={files} />,
    build: <BuildPage />,
    materials: <MaterialsPage files={files} />,
    gamepad: <GamepadPage session={gamepad} devices={devices} pad={pad} capture={capture} />,
    settings: <SettingsPage theme={theme} onTheme={setTheme} capture={capture} />,
  };

  // 键盘正归主机时，字打不进来。输入框本来就有焦点时，再单击它不会触发 focus，所以按下鼠标也算。
  const pauseToType = ({ target }: SyntheticEvent) => {
    if (isTextField(target)) pad.typing();
  };

  return (
    <div className="pl-app" data-page={route} onFocusCapture={pauseToType} onPointerDownCapture={pauseToType}>
      <StatusBar gamepad={gamepad} syncUncertain={files.syncUncertain} capture={capture} />
      <StopResultBanner gamepad={gamepad} devices={devices} />
      <nav className="pl-app-nav" aria-label="页面" inert={files.question !== null}>
        {ROUTES.map((r) => (
          <a key={r.id} href={href(r.id)} aria-current={r.id === route ? "page" : undefined}>
            {r.title}
          </a>
        ))}
      </nav>
      <main className="pl-app-main" inert={files.question !== null}>
        <h1 ref={heading} tabIndex={-1}>
          {title}
        </h1>
        {pages[route]}
      </main>
      {files.question && <UnsavedDialog question={files.question} />}
    </div>
  );
}

import { Color } from "three";

/** 依次为白天和夜晚。夜里偏蓝、压暗，海水、草地和沙滩仍分得清。 */
const COLORS = {
  /** 太阳，夜里是月亮。`disc` 是天上的光晕和水面的闪光。 */
  sun: ["#fff3dc", "#a9c4ff"],
  disc: ["#fff6df", "#c3d6ff"],
  /** 从天上和地面照过来的散射光，以及各个方向都一样的底光。 */
  above: ["#cfeaff", "#3f5f9c"],
  below: ["#c9b48a", "#1b2a44"],
  around: ["#fff8ec", "#26386a"],
  /** 天顶、半空，以及天边和远处的雾。 */
  zenith: ["#4fb2ec", "#0a1738"],
  middle: ["#a4daf4", "#1b3a70"],
  haze: ["#dff1f6", "#24457a"],
  /** 海水由浅到深、很远的地方，以及浪花。 */
  shallow: ["#aaf0dd", "#2f8f9e"],
  water: ["#62d6da", "#1f6d90"],
  deep: ["#3fa6da", "#123f74"],
  far: ["#86cdec", "#16396b"],
  foam: ["#ffffff", "#a9c9ec"],
  cloud: ["#ffffff", "#5f7bb0"],
  cloudGlow: ["#cfe6f2", "#24386b"],
} as const;
const POWERS = {
  sun: [2.75, 1.15],
  sky: [1.7, 1.25],
  around: [0.6, 0.75],
} as const;

type Name = keyof typeof COLORS;
const NAMES = Object.keys(COLORS) as Name[];
const ENDS = new Map(NAMES.map((name) => [name, COLORS[name].map((c) => new Color(c)) as [Color, Color]]));

/** 画面的光线。用到的地方直接引用这里的 `Color`，改变昼夜时一起变。 */
export class Daylight {
  readonly color = Object.fromEntries(NAMES.map((name) => [name, new Color(COLORS[name][0])])) as Record<Name, Color>;
  readonly power = { sun: 0, sky: 0, around: 0 };

  constructor() {
    this.blend(0);
  }

  /** `night` 从 0（白天）到 1（夜晚）。 */
  blend(night: number): void {
    for (const [name, [day, dark]] of ENDS) this.color[name].lerpColors(day, dark, night);
    for (const name of ["sun", "sky", "around"] as const) {
      const [day, dark] = POWERS[name];
      this.power[name] = day + (dark - day) * night;
    }
  }
}

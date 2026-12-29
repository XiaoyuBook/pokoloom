/** 岛和游戏画面，谁做主角。 */
export type Lead = "island" | "game";
export const other = (lead: Lead): Lead => (lead === "island" ? "game" : "island");

export interface Size {
  readonly width: number;
  readonly height: number;
}
export interface Box extends Size {
  readonly x: number;
  readonly y: number;
}

/** 小图四周的纸：白边、右侧的色条、底下的说明。单位为像素。 */
export const PAPER = { edge: 10, tab: 48, caption: 22 } as const;
/** 游戏做主角时，画面下面的白边有多宽。上半截写字，下半截是齿孔。 */
export const RIM = 50;
const LINE = 34;
const MARGIN = 16;
const PICTURE = 16 / 9;

/** 底下留给票签、手柄和急停的地方，与样式表里的大小一致。急停比票签高一截。 */
const FOOT = 80;
const STOP = 92;
const DESK = 325;
const HAND = 232;
/** 小图收到窗口边上时，露出多宽。 */
export const PEEK = 34;
/** 画面中间写说明的那张纸，留多高才写得下。 */
export const SHEET = 160;

export interface StageLayout {
  /**
   * 两张画面做主角时各占哪里。缩成小图时仍按这个大小排版，再把整张缩小：
   * 里面的东西不会重排，岛的镜头也不会动。
   */
  readonly full: Readonly<Record<Lead, Box>>;
  /** 各自缩成小图时的比例。 */
  readonly scales: Readonly<Record<Lead, number>>;
  /** 小图里的画面，和它四周的纸。 */
  readonly card: Box;
  readonly paper: Box;
  /** 游戏做主角时，画面下面的白边上能写字的地方。 */
  readonly line: Box;
  /** 游戏做主角时，小图压在画面中间那一带的右边，压住了多宽。画面中间写说明要让开它。 */
  readonly shade: number;
  /** 窗口窄，小图右侧没有色条。 */
  readonly narrow: boolean;
}

const clamp = (value: number, least: number, most: number) => Math.min(most, Math.max(least, value));

/** 小图画面四周的纸有多大。 */
export const paperOf = (picture: Size, narrow: boolean): Size => ({
  width: picture.width + PAPER.edge * 2 + (narrow ? 0 : PAPER.tab),
  height: picture.height + PAPER.edge + PAPER.caption,
});

/** `tucked`：小图收到窗口右边，只露出一条，不挡画面。 */
export function arrange(window: Size, lead: Lead, tucked = false): StageLayout {
  const { width, height } = window;
  const narrow = width < 760;
  // 大窗口里小图跟着变大；又高又窄的窗口里，再按高度收一收。
  const wanted = narrow ? clamp(width * 0.32, 120, 220) : clamp(width * 0.2, 240, 400);
  const scaleOf = (box: Size) => Math.min(wanted / box.width, (height * 0.27) / box.height);
  const pictureOf = (box: Size) => ({ width: box.width * scaleOf(box), height: box.height * scaleOf(box) });

  const across = Math.floor(Math.min(width, Math.max(1, height - FOOT) * PICTURE));
  const beside = paperOf(pictureOf(window), narrow).width + MARGIN * 2;
  const spare = width - across;
  const full = {
    island: { x: 0, y: 0, width, height },
    game: {
      // 窗口比画面宽时居中。旁边放得下整张小图，就把那一块让出来。
      x: Math.round((spare >= beside ? spare - beside : spare) / 2),
      y: 0,
      width: across,
      height: across / PICTURE,
    },
  };
  const { game } = full;

  const small = full[other(lead)];
  const picture = pictureOf(small);
  const paper = paperOf(picture, narrow);
  const x = tucked ? width - PEEK : width - MARGIN - paper.width;
  // 小图会挡住铺满的画面时，下面有空就贴到下面去。
  const below = game.height + MARGIN;
  const covers = !tucked && lead === "game" && game.x + game.width > x;
  const under = covers && below + paper.height <= height - STOP;
  const y = under ? below : MARGIN;
  const middle = !under && y + paper.height > (game.height - SHEET) / 2;
  const shade = lead === "game" && middle ? Math.max(0, game.x + game.width - x) : 0;

  // 票签和急停在更下面时，整条白边都能写字。小图贴在下面或收在边上时，写到它跟前为止。
  const bottom = game.height + LINE;
  const left = Math.max(game.x, bottom <= height - FOOT ? 0 : DESK) + MARGIN;
  const free = bottom <= height - STOP ? (under || tucked ? x : width) : width - HAND;
  const right = Math.min(game.x + game.width, free) - MARGIN;
  return {
    full,
    scales: { island: scaleOf(full.island), game: scaleOf(game) },
    card: { x: x + PAPER.edge, y: y + PAPER.edge, ...picture },
    paper: { x, y, ...paper },
    line: { x: left, y: game.height, width: Math.max(0, right - left), height: LINE },
    shade,
    narrow,
  };
}

/** 左下角的票签。每枚一种颜色，从它后面抽出来的信纸也是这个颜色。黄色留给选中的和拿在手上的。 */
export type TicketId = "plan" | "picture" | "device";
export const TONES = { plan: "blue", picture: "lilac", device: "mint" } as const satisfies Record<TicketId, string>;

/** 能打开的信纸。前三张从票签后面抽出来，后三张是铺开的大纸。同一时间只开一张。 */
export type PaperId = TicketId | "drawing" | "catalog" | "keys";
export const TICKET_OF: Readonly<Record<PaperId, TicketId>> = {
  plan: "plan",
  picture: "picture",
  device: "device",
  drawing: "plan",
  catalog: "plan",
  keys: "device",
};

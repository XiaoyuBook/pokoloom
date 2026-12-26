import { Color } from "three";
import type { Placeable } from "../../core";
import type { Tile } from "../world/tiles";
import { LEAFY, ROOFED, type Shape, type ShapeKind } from "./kinds";
import type { Roofing } from "./model";

/** 只看名称说不清样子，有图标时图标更好认。 */
const VAGUE = true;

/** 按名称认形体，排在前面的优先。 */
const NAMED_SHAPES: readonly (readonly [RegExp, ShapeKind, typeof VAGUE?])[] = [
  // 名字里带着别的物件，容易认错的
  [/凉亭/, "gazebo"],
  [/石灯笼/, "stoneLantern"],
  [/套组|水壶|尾草|道闸|无线输电/, "crate", VAGUE],
  [/碎片|鳞片$|珍珠$|贝壳$/, "crate", VAGUE],
  [/^破损的|(墙壁|带泥的砖|拱形砖)$|凸凸墙/, "block"],
  [/吊扇|吊挂招牌|吊挂菜单/, "hangingLamp", VAGUE],
  // 草木石头
  [/树桩/, "stump"],
  [/枯萎的.*(树|花篱)$/, "bareTree"],
  [/树苗|苗$/, "sprout"],
  [/嫩草|三叶草/, "sprigs"],
  [/浮萍|睡莲/, "pads"],
  [/花篱/, "flowerBush"],
  [/方形植栽|绿篱|树篱/, "hedge"],
  [/装饰树/, "partyTree"],
  [/椰子树/, "palm"],
  [/三角树|针叶|松树|杉树/, "fir"],
  [/(苹|桃|莓|梨|橙|果).*树$/, "fruitTree"],
  // 剩下名称是两个字加“树”的，结果子的居多
  [/^小?..树$/, "fruitTree"],
  [/树$|树（/, "tree"],
  [/蘑菇(?!.*灯)/, "mushroom"],
  [/冰柱|冰凌/, "icicle"],
  [/笋岩|石笋/, "spires"],
  [/水晶(?!球)/, "crystal"],
  [/珊瑚(?!.*灯)/, "coral"],
  [/漂流木|树枝/, "log", VAGUE],
  [/番茄|豆子/, "vineCrop"],
  [/马铃薯|萝卜/, "rootCrop"],
  [/小麦|稻穗/, "grain"],
  [/西瓜|南瓜(?!.*灯)/, "melon"],
  [/壁挂花|墙饰|花环|草环|挂饰/, "panel", VAGUE],
  [/缠缠藤蔓|海葡萄/, "vine", VAGUE],
  [/藤蔓|绿植|草叶/, "vine"],
  [/种植槽/, "planter"],
  [/盆花|植栽|盆栽|花瓶/, "pot", VAGUE],
  [/苔石|苔岩/, "mossRock"],
  [/苔藓|海中苔|沙丘/, "mound"],
  [/(炽热|冰冷|沙沙|潮湿|烟囱)岩石/, "rock", VAGUE],
  [/[^石]岩石?$|石头$|碎石|石材/, "rock"],
  // 灯火
  [/营火|篝火|火堆/, "campfire"],
  [/(蘑菇|朽木|损坏).*路灯|灯塔|摄影灯|电线杆/, "streetLamp", VAGUE],
  [/(双臂|吊挂|港口)路灯/, "twinLamp"],
  [/路灯|立灯/, "streetLamp"],
  [/壁灯|壁挂火炬/, "wallLamp", VAGUE],
  [/新潮吊灯/, "hangingLamp"],
  [/吊灯|灯笼|天花板|嵌灯|镜面球|荧光灯/, "hangingLamp", VAGUE],
  [/围边灯.*迷你/, "litCurbStub"],
  [/围边灯.*转角/, "litCurbCorner"],
  [/围边灯/, "litCurb"],
  [/围边.*迷你/, "curbStub"],
  [/围边.*转角/, "curbCorner"],
  [/围边/, "curb"],
  [/自然风台灯/, "lamp"],
  [/灯|火炬|蜡烛/, "lamp", VAGUE],
  // 铺在地上的
  [/铁轨/, "rail"],
  [/踏脚石/, "stones"],
  [/木板路|栈桥板|脚手架板/, "planks"],
  [/靠枕|坐垫/, "cushion"],
  [/圆形.*垫|造型垫|星星垫/, "roundMat"],
  [/装饰布|脏脏的布/, "mat", VAGUE],
  [/地垫|垫子|垫$|垫（|地毯|布$|井盖|凝土盖|（地面）|网地板|贴地|标记|(板|玻璃)（横放）/, "mat"],
  // 屋顶
  [/遮阳棚/, "awning"],
  [/凸凸.*(屋顶|屋瓦|棚顶)/, "hip"],
  [/凹凹.*(屋顶|屋瓦|棚顶)/, "valley"],
  [/斜斜.*(屋顶|屋瓦|棚顶)/, "slope"],
  [/三角屋顶/, "dormer"],
  [/水平.*(屋顶|屋瓦|棚顶)/, "flatRoof"],
  [/(屋顶|屋瓦)装饰|扇形屋顶/, "ridge"],
  [/棚$/, "canopy"],
  [/屋瓦|屋顶支撑/, "flatRoof", VAGUE],
  [/阳伞/, "parasol"],
  [/帐篷/, "tent"],
  // 门窗和墙
  [/迷你水门|^舱门$/, "door", VAGUE],
  [/栅门|弹簧门/, "gate"],
  [/卷帘门/, "shutter"],
  [/门(?!.*(铃|垫))/, "door"],
  [/窗帘/, "curtain"],
  [/彩色玻璃|掀盖窗/, "window", VAGUE],
  [/天窗|（倾斜）/, "skylight"],
  [/玻璃板/, "pane"],
  [/窗|玻璃/, "window"],
  [/楼梯/, "stairs"],
  [/滑梯/, "ladder", VAGUE],
  [/梯子|梯$/, "ladder"],
  [/木隔板/, "boards"],
  [/房屋隔板/, "partition"],
  [/栈桥/, "pier"],
  [/扶手|铁?金属网墙|^网$/, "panel", VAGUE],
  [/港口护栏|贝壳栏杆|拱桥/, "fence", VAGUE],
  [/拱形护栏/, "hoop"],
  [/栖杠/, "fence", VAGUE],
  [/栏|栅/, "fence"],
  [/柱.*上）/, "pillarHead"],
  [/柱.*中）/, "pillarShaft"],
  [/柱.*下）/, "pillarFoot"],
  [/转角柱|直立钢骨/, "post"],
  [/横木|横放钢骨/, "beam"],
  [/直立圆木/, "roundPost"],
  [/铁管（直立）/, "pipeUp"],
  [/铁管（横放）|水泥管/, "pipe"],
  [/铁管（/, "pipe", VAGUE],
  [/圆木$/, "log"],
  [/柱/, "pillar"],
  [/绳子|锁链|钢丝/, "rope"],
  [/铁框/, "cage"],
  // 家具
  [/吊床|沙滩椅|躺椅/, "lounger"],
  [/睡袋|被子/, "bedroll"],
  [/床/, "bed"],
  [/沙浴场/, "bed", VAGUE],
  [/沙发|包厢/, "sofa"],
  [/(工业风|庭园)长椅/, "settee"],
  [/长椅/, "bench"],
  [/凳|(工业风|圆木)椅|^铁椅/, "stool"],
  [/(造型|软绵绵)椅/, "chair", VAGUE],
  [/椅/, "chair"],
  [/脚手架$/, "canopy"],
  [/^铁架子$/, "table"],
  [/书架|(架子|架)$|架（/, "shelf"],
  [/镜/, "panel", VAGUE],
  [/(冷藏|展示)柜|[球怪棺].*柜/, "cabinet", VAGUE],
  [/柜$/, "cabinet"],
  [/梳妆台|冷藏/, "cabinet", VAGUE],
  [/柜台|吧台/, "counter"],
  [/圆.*桌|边桌|度假风桌|雅致桌|新潮桌|庭园桌/, "roundTable"],
  [/(造型|干草|花朵|云朵|甜点)桌|[球怪]桌/, "roundTable", VAGUE],
  [/桌$|桌子|工作台/, "table"],
  [/^(小|拍摄)?舞台[AB]?$/, "platform"],
  [/展示台|台座|供品台|台子|桌/, "table", VAGUE],
  // 摆设
  [/屏风|隔断|隔板/, "sign", VAGUE],
  [/海报|贴纸|相框|照片|挂轴|屏幕|白板|软木板|挂历|开关|壁挂/, "panel", VAGUE],
  [/画布|招牌|立牌|告示牌|指示|牌子|牌$/, "sign", VAGUE],
  [/奖杯/, "trophy", VAGUE],
  [/气球/, "balloon", VAGUE],
  [/礼物/, "gift", VAGUE],
  [/玩偶|摆件|摆饰|雕塑|石像|人偶|化石|像$|铠$/, "figure", VAGUE],
  [/喷泉/, "basin"],
  [/浴缸|水槽|沙池|水盆|洗手台/, "basin", VAGUE],
  [/^木桶$/, "barrel"],
  [/桶|罐|锅|缸|瓶/, "barrel", VAGUE],
  [/冰箱|洗衣机|微波炉|电脑|电视|打印机|发电机|熔炉|搅拌|机$|器$|炉|空调/, "machine", VAGUE],
  [/木箱$/, "crate"],
  [/箱|盒|财宝/, "crate", VAGUE],
  [/(球|叶子|沙子)小[窝屋]|石头小窝/, "hut"],
  [/中心|商店|都会|石头小屋/, "pavilion"],
  [/小屋|小家|豪宅/, "house"],
  [/屋|亭|塔/, "house", VAGUE],
  [/可爱的花$|郁金香/, "tulip"],
  [/花$|花丛/, "flower"],
  [/嫩|海藻|水草/, "grass"],
  [/色草$|草丛|^草$/, "tallGrass"],
  [/草|藻|蕨|苔/, "grass"],
];
const BY_CATEGORY: Record<string, ShapeKind> = {
  方块: "block",
  家具: "table",
  栅栏: "fence",
  照明: "lamp",
  装饰: "figure",
  自然: "bush",
};
/** 坏了、旧了的样子没法用默认形体表示。 */
const WORN = /^(损坏|断裂|破|生锈|崩坏|脏脏)/;

const TILES_BY_NAME: readonly (readonly [RegExp, Tile])[] = [
  [/矿/, "ore"],
  [/砖墙|砖块|红砖|石砌|碎砖|石砖/, "brick"],
  [/沙子?(?!发|滩)/, "sand"],
  [/土|泥/, "soil"],
  [/地毯|毛毡|棉|绵|布|榻榻米|垫|枕|棚/, "weave"],
  [/稻草|干草|藻/, "straw"],
  [/叶子|苔/, "leaf"],
  [/木|竹|圆木/, "plank"],
  [/冰|水晶|玻璃|水$|彩光|霓虹|温泉/, "glass"],
  [/铁|钢|金属|铜|黄金/, "metal"],
  [/砖|地板|瓷|大理石|马赛克|格纹/, "tile"],
  [/石墙|石地|石柱|石头/, "stone"],
  [/岩|石/, "rock"],
];
const ROOFINGS: readonly (readonly [RegExp, Roofing])[] = [
  [/棚/, "cloth"],
  [/鳞片/, "scale"],
  [/凹凸/, "roll"],
  [/石头|屋瓦/, "slab"],
];

export function shapeOf(p: Placeable): Shape {
  const tile = TILES_BY_NAME.find(([pattern]) => pattern.test(p.name))?.[1] ?? null;
  if (p.category === "方块") {
    const turf = /草皮|草原/.test(p.name) && !/地板/.test(p.name);
    return { kind: turf ? "turf" : "block", tile: tile ?? "plain", sure: true, mount: "floor" };
  }
  const named = NAMED_SHAPES.find(([pattern]) => pattern.test(p.name));
  const kind =
    named?.[1] ?? BY_CATEGORY[p.category] ?? (p.size.x * p.size.z > 8 ? "house" : "crate");
  const roofing = ROOFED.has(kind) ? ROOFINGS.find(([pattern]) => pattern.test(p.name))?.[1] : undefined;
  return {
    kind,
    tile,
    ...(roofing && { roofing }),
    sure: named !== undefined && !named[2] && !WORN.test(p.name),
    mount: kind === "panel" || kind === "wallLamp" ? "wall" : kind === "hangingLamp" ? "ceiling" : "floor",
  };
}

const PIGMENTS = [
  "#e9a08a", "#f0c878", "#b9d67c", "#8fcab0", "#8fbfe0", "#b3a4de", "#eeb0c8", "#e6d3b0",
  "#c9a27c", "#a9b6be",
] as const;

/** 名称里写明材质或颜色时，默认主色与之相符。 */
const NAMED_COLORS: readonly (readonly [RegExp, string])[] = [
  [/枯萎的.*树/, "#8f7f73"],
  [/枯萎|干旱/, "#d8c27a"],
  [/粉红|樱/, "#f2a9c0"],
  [/浅蓝/, "#a9dcee"],
  [/红砖|砖块/, "#d9866a"],
  [/红/, "#e27c68"],
  [/橙|橘/, "#f0a45e"],
  [/黄金|金珠|金矿|小麦/, "#f3cb58"],
  [/黄/, "#f2d06a"],
  [/草皮|草原/, "#c9de6c"],
  [/绿|草|苔|叶/, "#a4cf5c"],
  [/蓝/, "#74b2e2"],
  [/紫/, "#b295de"],
  [/洁白|白|雪|奶油/, "#f6f2e8"],
  [/黑/, "#666a78"],
  [/灰/, "#b3b8bd"],
  [/褐|棕/, "#b88a5e"],
  [/冰|玻璃/, "#c6ecf5"],
  [/水泥/, "#b9bcba"],
  [/湿.*[土泥]/, "#a0714a"],
  [/水(?!平)|海(?![报边岸])/, "#79cfe0"],
  [/沙|贝壳/, "#f4e3bb"],
  [/木|竹|床|桌|椅/, "#d8a86e"],
  [/土|泥/, "#d2a06c"],
  [/铜/, "#d8935f"],
  [/铁|钢|金属/, "#b3bfc8"],
  [/煤/, "#5f6470"],
  [/石/, "#c4beb2"],
  [/岩/, "#cbb59a"],
];
const NAMED_ACCENTS: readonly (readonly [RegExp, string])[] = [
  [/苹|番茄/, "#f0604a"],
  [/桃/, "#f9b3b6"],
  [/莓/, "#6db8ee"],
  [/柠檬/, "#f4dc62"],
  [/豆/, "#c3dd62"],
  [/马铃薯/, "#e8c98c"],
  [/萝卜|橘|橙/, "#f0924a"],
  [/盆|瓶|植栽/, "#d98b62"],
];
const BLOOMS = ["#f79ab8", "#ffd95e", "#ff8f7c", "#b79bea", "#8fc4f5", "#ffffff"] as const;

/** 名称没有提示时，草木用绿色，其他由 asset_key 稳定地选出默认主色。 */
export function defaultColor(p: Placeable): Color {
  if (LEAFY.has(shapeOf(p).kind) && !/枯萎|[红黄橙紫蓝白粉]/.test(p.name)) return new Color("#9fd650");
  const named = NAMED_COLORS.find(([pattern]) => pattern.test(p.name));
  return new Color(named?.[1] ?? PIGMENTS[hash(p.assetKey) % PIGMENTS.length]);
}
/** 花果的默认颜色。 */
export function defaultAccent(p: Placeable): Color {
  const named = NAMED_ACCENTS.find(([pattern]) => pattern.test(p.name));
  return new Color(named?.[1] ?? BLOOMS[hash(p.assetKey) % BLOOMS.length]);
}

function hash(text: string): number {
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 16777619) >>> 0;
  return h;
}

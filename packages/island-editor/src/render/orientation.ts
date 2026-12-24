import { Matrix4 } from "three";
import type { Box, Rotation, Vec3 } from "../core";

/**
 * 模型以 0° 占地的底面中心为原点，正面朝 +z。返回放到 `box` 时的变换。
 * y_cw 是俯视顺时针，而 Three.js 绕 y 的正角是俯视逆时针，所以取负。
 */
export function pieceMatrix(
  box: Box,
  rotation: Rotation,
  origin: Vec3,
  out = new Matrix4(),
): Matrix4 {
  return out
    .makeRotationY((-rotation * Math.PI) / 180)
    .setPosition(
      box.min.x - origin.x + box.size.x / 2,
      box.min.y - origin.y,
      box.min.z - origin.z + box.size.z / 2,
    );
}

/** 单位立方体（角在原点）铺满 `box` 的变换。 */
export function boxMatrix(box: Box, origin: Vec3, out = new Matrix4()): Matrix4 {
  return out
    .makeScale(box.size.x, box.size.y, box.size.z)
    .setPosition(box.min.x - origin.x, box.min.y - origin.y, box.min.z - origin.z);
}

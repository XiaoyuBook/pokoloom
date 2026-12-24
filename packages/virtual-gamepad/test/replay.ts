import * as fc from "fast-check";

/**
 * 失败时 fast-check 会打印 seed 与 path。重放：
 * `FC_SEED=<seed> FC_PATH=<path> npm test -- -t "<用例名>"`
 */
const { FC_SEED, FC_PATH } = process.env;
fc.configureGlobal({
  numRuns: 300,
  ...(FC_SEED ? { seed: Number(FC_SEED) } : {}),
  ...(FC_PATH ? { path: FC_PATH } : {}),
});

export { fc };

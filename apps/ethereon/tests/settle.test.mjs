import test from "node:test";
import assert from "node:assert/strict";
import { moved } from "../src/lib/settle.ts";

test("solo los pedidos que cambiaron de lugar", () => {
  assert.deepEqual(moved([], [1, 2]), [1, 2]);
  assert.deepEqual(moved([1, 2], [1, 2, 3]), [3], "uno nuevo abajo no mueve a los demas");
  assert.deepEqual(moved([1, 2, 3], [2, 3]), [2, 3], "se fue el de arriba");
  assert.deepEqual(moved([1, 2, 3], [1, 3]), [3]);
  assert.deepEqual(moved([1, 2], [1, 2]), []);
});

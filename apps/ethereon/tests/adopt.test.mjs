import test from "node:test";
import assert from "node:assert/strict";
import { claimPanes } from "../src/lib/adopt.ts";

test("cada panel de un mosaico vuelve a su shell, tambien el primero", () => {
  const tabs = [{ eid: 1, members: [{ eid: 1 }, { eid: 2 }] }, { eid: 3 }];
  assert.deepEqual([...claimPanes(tabs, new Set([1, 2, 3]))], [1, 2, 3]);
  assert.deepEqual(tabs[0].members.map((m) => m.eid), [1, 2]);
  assert.equal(tabs[1].eid, 3);
});

test("una shell que quedo sin mostrar vuelve en una pestaña nueva", () => {
  // Asi quedaba la sesion despues de actualizar a la 3.22.2: la 1 viva, y nadie la muestra.
  const tabs = [{ eid: 1, members: [{ eid: 5 }, { eid: 2 }] }];
  const used = claimPanes(tabs, new Set([1, 2, 5]));
  assert.deepEqual([1, 2, 5].filter((id) => !used.has(id)), [1]);
});

test("una shell que ya no esta, o que otra pestaña tomo, no se toma", () => {
  const tabs = [{ eid: 1 }, { eid: 1 }, { eid: 9 }];
  assert.deepEqual([...claimPanes(tabs, new Set([1]))], [1]);
  assert.deepEqual(tabs.map((t) => t.eid), [1, undefined, undefined]);
});

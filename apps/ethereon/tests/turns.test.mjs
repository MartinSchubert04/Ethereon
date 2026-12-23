// Los dialogos de a uno: `npm test` en apps/ethereon.
import test from "node:test";
import assert from "node:assert/strict";
import { Turns } from "../src/lib/turns.ts";

const later = (ms) => new Promise((r) => setTimeout(r, ms));

test("el segundo espera a que se conteste el primero, y un momento mas", async () => {
  const seen = [];
  const t = new Turns((x) => seen.push(x), () => false, 40);
  t.add("a");
  t.add("b");
  t.add("c");
  assert.deepEqual(seen, ["a"]);
  t.done();
  t.add("d");
  assert.deepEqual(seen, ["a"], "ni en la pausa");
  await later(80);
  assert.deepEqual(seen, ["a", "b"]);
  t.done();
  await later(80);
  t.done();
  await later(80);
  assert.deepEqual(seen, ["a", "b", "c", "d"]);
  t.done();
  await later(80);
  t.add("e");
  assert.equal(seen.at(-1), "e", "sin nadie esperando sale en el momento");
});

test("saltea los que ya no hacen falta", async () => {
  const seen = [];
  const t = new Turns((x) => seen.push(x), (x) => x === "igual", 1);
  t.add("a");
  t.add("igual");
  t.add("igual");
  t.done();
  await later(20);
  t.add("b");
  assert.deepEqual(seen, ["a", "b"]);
});

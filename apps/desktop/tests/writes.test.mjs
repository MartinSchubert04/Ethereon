import test from "node:test";
import assert from "node:assert/strict";
import { Writes } from "../src/lib/writes.ts";

const tick = () => new Promise((r) => setTimeout(r, 0));

test("lo escrito sale en orden, de a un envio por sesion", async () => {
  const sent = [];
  const open = [];
  const w = new Writes((id, d) => (sent.push([id, d]), new Promise((ok, bad) => open.push({ ok, bad }))));
  const all = [w.write(1, "a"), w.write(1, "b"), w.write(1, "c"), w.write(2, "x")];
  assert.deepEqual(sent, [[1, "a"], [2, "x"]], "el primero sale ya, y otra sesion no espera");
  open[0].ok();
  await tick();
  assert.deepEqual(sent.slice(2), [[1, "bc"]], "lo que esperaba va junto");
  w.write(1, "d");
  assert.equal(sent.length, 3);
  open[2].ok();
  await tick();
  assert.deepEqual(sent[3], [1, "d"]);
  open[3].ok();
  open[1].ok();
  await Promise.all(all);
  await tick();
  w.write(1, "e");
  assert.deepEqual(sent[4], [1, "e"], "sin nada en camino sale enseguida");
});

test("si uno falla, el siguiente sale igual", async () => {
  let n = 0;
  const sent = [];
  const w = new Writes((_, d) => (sent.push(d), n++ ? Promise.resolve() : Promise.reject(new Error("no"))));
  const a = w.write(1, "a");
  const b = w.write(1, "b");
  await assert.rejects(a);
  await b;
  assert.deepEqual(sent, ["a", "b"]);
});

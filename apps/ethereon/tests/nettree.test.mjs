// El arbol del mapa de red: `node --test apps/ethereon/tests/nettree.test.mjs` (Node 22.18 o mas,
// que lee TypeScript solo).
import test from "node:test";
import assert from "node:assert/strict";
import { buildTree, layout } from "../src/lib/nettree.ts";

const hop = (ttl, ip, last = false) => ({ ttl, ip, host: null, dns: null, rtts: ip ? [5, 6, 7] : [null, null, null], last });
const trace = (host, hops, reached = true) => ({ host, address: host, ip: null, hops, reached, via: [], error: null });
const [A, B, C] = ["192.0.2.1", "192.0.2.2", "192.0.2.3"];
const [D, E] = ["203.0.113.10", "203.0.113.20"];

/** Los nodos, despues de revisar que no haya claves repetidas: Svelte corta el dibujo si las hay. */
function draw(traces) {
  const { nodes, edges } = layout(buildTree(traces));
  assert.equal(new Set(nodes.map((n) => n.key)).size, nodes.length, "repeated node key");
  assert.equal(new Set(edges.map((e) => `${e.from.key}>${e.to.key}`)).size, edges.length, "repeated edge key");
  return nodes;
}

test("los caminos que comparten routers se juntan, y el destino muestra su IP", () => {
  const nodes = draw([trace("h1", [hop(1, A), hop(2, B), hop(3, D, true)]), trace("h2", [hop(1, A), hop(2, B), hop(3, E, true)])]);
  assert.equal(nodes.length, 5);
  const h1 = nodes.find((n) => n.label === "h1");
  assert.equal(h1.kind, "host");
  assert.equal(h1.sub, D);
});

test("un router no contesto en una sola de las trazas", () => {
  draw([trace("h1", [hop(1, A), hop(2, B), hop(3, C), hop(4, D, true)]), trace("h2", [hop(1, A), hop(2, null), hop(3, C), hop(4, E, true)])]);
});

test("el mismo router contesta dos saltos seguidos", () => {
  draw([trace("h1", [hop(1, A), hop(2, B), hop(3, B), hop(4, D, true)])]);
});

test("dos caminos distintos al mismo destino", () => {
  draw([trace("h1", [hop(1, A), hop(2, B), hop(3, D, true)]), trace("h2", [hop(1, A), hop(2, C), hop(3, D, true)])]);
});

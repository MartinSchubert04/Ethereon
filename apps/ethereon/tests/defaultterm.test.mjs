// La terminal predeterminada: `npm test` en apps/ethereon.
import test from "node:test";
import assert from "node:assert/strict";
import { defaultTerm, localRows } from "../src/lib/defaultterm.ts";

const shells = ["pwsh", "powershell", "cmd", "wsl"];

test("sin elegir, todo como siempre", () => {
  assert.deepEqual(localRows(shells, true, ""), ["etherm", ...shells]);
  assert.deepEqual(localRows(shells, false, ""), shells);
  assert.deepEqual(defaultTerm(shells, true, ""), { shell: "pwsh" });
  assert.equal(defaultTerm([], false, ""), null);
});

test("la elegida va primera y es la que abre el atajo", () => {
  assert.deepEqual(localRows(shells, true, "cmd"), ["cmd", "etherm", "pwsh", "powershell", "wsl"]);
  assert.deepEqual(defaultTerm(shells, true, "cmd"), { shell: "cmd", engine: "ethereon" });
  assert.equal(localRows(shells, true, "etherm")[0], "etherm");
  assert.deepEqual(defaultTerm(shells, true, "etherm"), { shell: "default", engine: "etherm" });
  assert.deepEqual(defaultTerm([], true, "etherm"), { shell: "default", engine: "etherm" });
});

test("si la elegida ya no esta instalada, vuelve a lo de siempre", () => {
  assert.deepEqual(localRows(shells, false, "etherm"), shells);
  assert.deepEqual(defaultTerm(shells, false, "etherm"), { shell: "pwsh" });
  assert.deepEqual(localRows(shells, true, "gitbash"), ["etherm", ...shells]);
  assert.deepEqual(defaultTerm(shells, true, "gitbash"), { shell: "pwsh" });
});

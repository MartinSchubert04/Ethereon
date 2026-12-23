// `$effect.pre` corre mientras el componente se arma: si usa algo que se declara mas abajo, el
// componente se cae al abrirse (paso con ApprovalList en la 3.22.0). TypeScript no lo marca, porque
// el uso esta adentro de una funcion.
import test from "node:test";
import assert from "node:assert/strict";
import { globSync, readFileSync } from "node:fs";
import ts from "typescript";

/** Lo que cada `$effect.pre` de `code` usa y se declara (en el nivel de arriba) mas abajo. */
function tooEarly(code) {
  const file = ts.createSourceFile("x.ts", code, ts.ScriptTarget.Latest, true);
  const declared = new Map();
  const names = (n) => (ts.isIdentifier(n) ? declared.set(n.text, n.pos) : n.elements.forEach((e) => e.name && names(e.name)));
  for (const s of file.statements) if (ts.isVariableStatement(s)) s.declarationList.declarations.forEach((d) => names(d.name));
  const bad = [];
  for (const s of file.statements) {
    if (!ts.isExpressionStatement(s) || !s.getText().startsWith("$effect.pre(")) continue;
    const walk = (n) => {
      const member = ts.isPropertyAccessExpression(n.parent) && n.parent.name === n;
      if (ts.isIdentifier(n) && !member && declared.get(n.text) > s.end) bad.push(n.text);
      ts.forEachChild(n, walk);
    };
    ts.forEachChild(s, walk);
  }
  return bad;
}

test("un $effect.pre no usa lo que se declara despues", () => {
  assert.deepEqual(tooEarly("$effect.pre(() => { later.length; });\nconst later = $derived([]);"), ["later"]);
  assert.deepEqual(tooEarly("const now = 1;\n$effect.pre(() => { now; x.now; });"), []);
  const src = new URL("../src/", import.meta.url);
  const files = globSync("**/*.svelte", { cwd: src });
  assert.ok(files.length > 20, "no se encontraron los componentes");
  for (const f of files) {
    const code = readFileSync(new URL(f.replaceAll("\\", "/"), src), "utf8");
    for (const [, script] of code.matchAll(/<script[^>]*>([\s\S]*?)<\/script>/g)) assert.deepEqual(tooEarly(script), [], f);
  }
});

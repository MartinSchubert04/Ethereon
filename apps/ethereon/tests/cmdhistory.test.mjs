// Que comandos se guardan para las sugerencias: `npm test` en apps/ethereon.
import test, { beforeEach } from "node:test";
import assert from "node:assert/strict";

const store = new Map();
globalThis.localStorage = {
  getItem: (k) => store.get(k) ?? null,
  setItem: (k, v) => store.set(k, v),
  removeItem: (k) => store.delete(k),
};
const { looksSecret, remember, commandsOf, tidy, forgetAll } = await import("../src/lib/cmdhistory.ts");
beforeEach(() => forgetAll());

test("lo que lleva una clave no se guarda", () => {
  for (const c of [
    "mysql -u root -pHunter2 shop",
    "claude mcp add --transport http ethereon http://127.0.0.1:47321/mcp --header 'Authorization: Bearer abc'",
    "export DB_PASSWORD=x",
    "export AWS_SECRET_ACCESS_KEY=x",
    "psql postgres://app:clave@db/x",
    "curl -u admin:admin https://x",
    "curl -H 'X-Api-Key: 1' https://x",
    "redis-cli -a clave info",
    "sshpass -p x ssh a@b",
    "git clone https://ghp_abc@github.com/x/y",
    "net user martin Clave1",
    "docker login -u me --password-stdin",
    "az login --service-principal -p Zm9vYmFyMTIzNDU2Nzg5MFFXRVJUWQ",
    "ConvertTo-SecureString 'x' -AsPlainText",
  ])
    assert.ok(looksSecret(c), c);
});

test("los comandos de siempre si", () => {
  for (const c of [
    "git checkout 4295d5e0c1b2a3948576aabbccddeeff00112233",
    "docker logs -f web",
    "cd C:/Users/Martin/Desktop/ComputerScience/Projects/Ethereon",
    "cargo test -p ethereon-core --test acceptance -- --ignored",
    "ssh -p 2222 root@web",
    "mysql -u root -p shop",
    "curl -s https://example.com/a?b=c",
    "kubectl get pods -n monitoring -o wide",
    "ls -la /var/log/nginx/access.log",
  ])
    assert.ok(!looksSecret(c), c);
});

test("lo guardado por una version de antes se limpia", () => {
  store.set("ethereon.history", JSON.stringify({ pwsh: ["ls", "$env:TOKEN='x'", 3], raro: "no" }));
  tidy();
  assert.deepEqual(JSON.parse(store.get("ethereon.history")), { pwsh: ["ls"] });
  remember("pwsh", "dir");
  remember("pwsh", "ls");
  remember("pwsh", "echo $PASSWORD");
  assert.deepEqual(commandsOf("pwsh"), ["dir", "ls"]);
  forgetAll();
  assert.deepEqual(commandsOf("pwsh"), []);
  assert.equal(store.size, 0);
});

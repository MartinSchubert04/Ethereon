//! Pruebas de aceptacion de la spec contra servidores SSH reales (tests/ssh-fixture), mas
//! las de archivos del agente por SFTP (`file_transfer`, y por MCP en `mcp_over_http`).
//!
//!   bash crates/ethereon-core/tests/ssh-fixture/up.sh <carpeta>
//!   ETHEREON_TEST_KEY=<carpeta>/key cargo test -p ethereon-core --test acceptance -- --ignored --nocapture

use std::sync::Arc;
use ethereon_core::broker::Decision;
use ethereon_core::model::*;
use ethereon_core::ssh::SshError;
use ethereon_core::transfer::Direction;
use ethereon_core::{Broker, Error, Notifier};

struct Quiet;
impl Notifier for Quiet {
    fn event(&self, _: &str, _: serde_json::Value) {}
    fn notify(&self, _: &str, _: &str, _: &str) {}
}

const PW: &str = "tester-pass-123";
const VAULT_TOKEN: &str = "Sup3r-S3cret-Value";

fn cred(id: &str, kind: CredentialKind, secret: &str) -> Credential {
    Credential { id: id.into(), kind, username: String::new(), secret: secret.into(), passphrase: String::new(), certificate: String::new(), note: String::new() }
}

async fn trust_all(b: &Broker, host: &str) {
    for _ in 0..3 {
        match b.test_host(host).await.unwrap() {
            Some(SshError::HostKeyUnknown { addr, fingerprint, algorithm, .. }) => {
                println!("confirmo {addr} {fingerprint}");
                b.trust_host_key(&addr, &fingerprint, &algorithm).await.unwrap();
            }
            None => return,
            Some(e) => panic!("{e}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "necesita los contenedores de tests/ssh-fixture"]
async fn acceptance() {
    let key = std::fs::read_to_string(std::env::var("ETHEREON_TEST_KEY").expect("ETHEREON_TEST_KEY")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let b = Broker::new(dir.path().to_path_buf(), Arc::new(Quiet));
    b.create("master-password-1").unwrap();
    b.write(|d| {
        d.credentials.push(cred("bastion-key", CredentialKind::PrivateKey, &key));
        d.credentials.push(cred("target-pw", CredentialKind::Password, PW));
        d.credentials.push(cred("target-sudo", CredentialKind::SudoPassword, PW));
        d.credentials.push(cred("db-token", CredentialKind::ApiToken, VAULT_TOKEN));
        d.hosts.push(Host {
            name: "bastion".into(),
            hostname: "127.0.0.1".into(),
            port: 2222,
            user: "tester".into(),
            credential: "bastion-key".into(),
            policy: Some(Policy { mode: Mode::Inspect, ..Default::default() }),
            ..Default::default()
        });
        d.hosts.push(Host {
            name: "app".into(),
            hostname: "target".into(),
            port: 22,
            user: "tester".into(),
            credential: "target-pw".into(),
            sudo_credential: Some("target-sudo".into()),
            jump: vec!["bastion".into()],
            env: Env::Test,
            description: "internal app server".into(),
            policy: Some(Policy { mode: Mode::Guarded, ..Default::default() }),
            ..Default::default()
        });
        d.hosts.push(Host {
            name: "nopass".into(),
            hostname: "target".into(),
            port: 22,
            user: "nopass".into(),
            credential: "target-pw".into(),
            sudo_credential: Some("target-sudo".into()),
            jump: vec!["bastion".into()],
            policy: Some(Policy { mode: Mode::Free, ..Default::default() }),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    let (_, token) = b.create_device("test-pc", Some(1), vec![]).unwrap();
    let ctx = b.authenticate(&token, "127.0.0.1", "s1").unwrap();

    // Sin huella confirmada no hay conexion.
    let e = b.agent_run(&ctx, "app", "uptime", false, "check").await.unwrap_err();
    // Al agente se le dice que falta confirmarla, sin direcciones ni usuarios; la persona ve
    // la huella en la alerta.
    let leaks = |s: &str| ["127.0.0.1", "target", "tester", "SHA256:"].iter().any(|x| s.contains(x));
    assert!(e.to_string().contains("not confirmed yet") && !leaks(&e.to_string()), "{e}");
    assert!(matches!(b.alerts()[0].error, SshError::HostKeyUnknown { .. }));
    trust_all(&b, "app").await;

    // El agente no ve IPs, usuarios ni credenciales.
    let hosts = serde_json::to_string(&b.agent_list_hosts(&ctx).unwrap()).unwrap();
    assert!(hosts.contains("internal app server") && !hosts.contains("127.0.0.1") && !hosts.contains("target-pw"));

    // El sistema del host (para el icono) se detecta una vez y queda en el vault, sin llegar al agente.
    let app = b.read(|d| d.hosts.iter().find(|h| h.name == "app").cloned()).unwrap().unwrap();
    b.detect_os("app", &b.connection(&app).await.unwrap()).await.unwrap();
    let os = b.read(|d| d.hosts.iter().find(|h| h.name == "app").and_then(|h| h.os.clone())).unwrap();
    println!("os -> {os:?}");
    assert!(os.is_some_and(|o| !o.is_empty()));
    assert!(!serde_json::to_string(&b.agent_list_hosts(&ctx).unwrap()).unwrap().contains("\"os\""));

    // 1. Un archivo con un secreto del vault vuelve con ***.
    let r = b.agent_run(&ctx, "app", "cat notes.txt", false, "read notes").await.unwrap();
    println!("cat -> {:?}", r.stdout);
    assert!(!r.stdout.contains(VAULT_TOKEN) && r.stdout.contains("***") && r.masked == 1);

    // 2. sudo sin que la contrasena aparezca en la salida, la auditoria ni los procesos.
    let r = b.agent_run(&ctx, "app", "id -u", true, "need root").await.unwrap();
    println!("sudo id -u -> {:?} {:?} exit {:?}", r.stdout, r.stderr, r.exit_code);
    assert_eq!(r.stdout.trim(), "0");
    assert_eq!(r.masked, 0, "the password never reached the output");
    let (slow, ps) = tokio::join!(
        b.agent_run(&ctx, "app", "sleep 2; echo done", true, "slow"),
        async {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            b.agent_run(&ctx, "app", "ps -ef", false, "processes").await
        }
    );
    let ps = ps.unwrap();
    assert!(ps.stdout.contains("sudo -k -S"), "sudo was running while ps looked: {}", ps.stdout);
    assert_eq!(ps.masked, 0, "the password is not in any command line");
    assert_eq!(slow.unwrap().stdout.trim(), "done");
    // Con NOPASSWD sudo no lee la contrasena: el comando tampoco la puede leer (ni en base64,
    // que no se enmascararia), y la entrada del sudo de arriba ya esta vacia.
    let r = b.agent_run(&ctx, "nopass", "id -u; cat | base64; timeout 2 cat /proc/$PPID/fd/0 | base64", true, "nopasswd").await.unwrap();
    println!("sudo NOPASSWD -> {:?} {:?}", r.stdout, r.stderr);
    assert_eq!((r.stdout.trim(), r.masked), ("0", 0));
    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    assert!(!audit.contains(PW) && !audit.contains(VAULT_TOKEN));

    // 3. Un comando prohibido escondido en un pipe o en $( ) se rechaza.
    for cmd in ["ls | rm -rf /tmp/x", "echo $(cat /etc/shadow)", "uptime; `shutdown now`", "cat ~/.ssh/authorized_keys"] {
        let e = b.agent_run(&ctx, "app", cmd, false, "x").await.unwrap_err();
        println!("{cmd} -> {e}");
        assert!(e.to_string().contains("rejected"), "{cmd}: {e}");
    }
    // Solo lectura: lo que no esta en la lista no corre.
    assert!(b.agent_run(&ctx, "bastion", "touch x", false, "x").await.is_err());
    assert_eq!(b.agent_run(&ctx, "bastion", "df -h | head -2", false, "x").await.unwrap().exit_code, Some(0));

    // Aprobacion: una persona cambia el comando antes de aprobarlo.
    b.write(|d| {
        d.hosts.iter_mut().find(|h| h.name == "app").unwrap().policy = Some(Policy { mode: Mode::Approval, ..Default::default() });
        Ok(())
    })
    .unwrap();
    let pending = b.agent_run(&ctx, "app", "echo hola", false, "say hi");
    let approve = async {
        loop {
            if let Some(a) = b.approvals().first() {
                assert_eq!(a.reason, "say hi");
                b.resolve(a.id, Decision::ApproveEdited { command: "echo chau".into() }).unwrap();
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    let (r, _) = tokio::join!(pending, approve);
    assert_eq!(r.unwrap().stdout.trim(), "chau");

    // 4. Con el vault bloqueado, todo falla.
    b.lock().await;
    assert!(matches!(b.agent_run(&ctx, "app", "uptime", false, "x").await, Err(Error::Locked)));
    assert!(b.authenticate(&token, "", "").is_err());
    b.unlock("master-password-1").unwrap();
    assert!(b.audit_verify().unwrap().is_ok());

    // 5. Si cambia la clave del host, la conexion se bloquea.
    b.write(|d| {
        d.hosts.iter_mut().find(|h| h.name == "app").unwrap().policy = Some(Policy { mode: Mode::Guarded, ..Default::default() });
        d.known_hosts.iter_mut().find(|k| k.addr == "target:22").unwrap().fingerprint = "SHA256:somethingelse".into();
        Ok(())
    })
    .unwrap();
    b.drop_connections().await;
    let e = b.agent_run(&ctx, "app", "uptime", false, "x").await.unwrap_err();
    println!("key changed -> {e}");
    assert!(e.to_string().contains("CHANGED") && !leaks(&e.to_string()));
    assert_eq!(b.alerts().len(), 1);
    assert!(matches!(b.alerts()[0].error, SshError::HostKeyChanged { .. }));

    // Interruptor general.
    b.set_agent_enabled(false).unwrap();
    assert!(b.agent_list_hosts(&ctx).is_err());
}

/// Cambia las reglas de un host. Sin limite de frecuencia que moleste: la prueba hace mas
/// de 30 pedidos por minuto al mismo host.
fn set_policy(b: &Broker, host: &str, p: Policy) {
    b.write(|d| {
        d.hosts.iter_mut().find(|h| h.name == host).unwrap().policy = Some(Policy { max_per_minute: 1000, ..p });
        Ok(())
    })
    .unwrap();
}

/// Archivos del agente por SFTP contra los contenedores: bajar enmascarado, reglas `path:`
/// que no se esquivan con `..` ni con enlaces, binarios y tamano, subir sin pisar un enlace
/// duro, archivos locales cerrados, solo lectura, aprobacion y auditoria.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "necesita los contenedores de tests/ssh-fixture"]
async fn file_transfer() {
    let key = std::fs::read_to_string(std::env::var("ETHEREON_TEST_KEY").expect("ETHEREON_TEST_KEY")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let b = Broker::new(dir.path().join("data"), Arc::new(Quiet));
    b.create("master-password-1").unwrap();
    b.write(|d| {
        d.credentials.push(cred("bastion-key", CredentialKind::PrivateKey, &key));
        d.credentials.push(cred("target-pw", CredentialKind::Password, PW));
        d.credentials.push(cred("db-token", CredentialKind::ApiToken, VAULT_TOKEN));
        d.hosts.push(Host {
            name: "bastion".into(),
            hostname: "127.0.0.1".into(),
            port: 2222,
            user: "tester".into(),
            credential: "bastion-key".into(),
            policy: Some(Policy { mode: Mode::Inspect, files: true, ..Default::default() }),
            ..Default::default()
        });
        d.hosts.push(Host {
            name: "app".into(),
            hostname: "target".into(),
            port: 22,
            user: "tester".into(),
            credential: "target-pw".into(),
            jump: vec!["bastion".into()],
            policy: Some(Policy { mode: Mode::Free, max_per_minute: 1000, ..Default::default() }),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    trust_all(&b, "app").await;
    let (_, token) = b.create_device("pc", None, vec![]).unwrap();
    let ctx = b.authenticate(&token, "127.0.0.1", "s1").unwrap();
    let run = |cmd: &'static str| {
        let (b, ctx) = (&b, &ctx);
        async move { b.agent_run(ctx, "app", cmd, false, "setup").await.unwrap().stdout }
    };
    // Lo que el agente no deberia poder alcanzar, armado con `run` en modo Free.
    run("rm -f innocent sshdir up.txt hard.txt script.sh big.txt rand.bin; ln -s .ssh/authorized_keys innocent; ln -s .ssh sshdir; \
         head -c 100 /dev/urandom > rand.bin; head -c 2048 /dev/zero | tr '\\0' a > big.txt; \
         printf '#!/bin/sh\\necho v1\\n' > script.sh; chmod 750 script.sh")
        .await;

    // Apagado por defecto.
    let e = b.agent_download(&ctx, "app", "notes.txt", "x").await.unwrap_err().to_string();
    assert!(e.contains("not enabled"), "{e}");
    set_policy(&b, "app", Policy { mode: Mode::Guarded, files: true, ..Default::default() });

    // Bajar: el texto vuelve enmascarado y la ruta resuelta (con el usuario) no aparece.
    let r = b.agent_download(&ctx, "app", "notes.txt", "read notes").await.unwrap();
    println!("download -> {r:?}");
    assert_eq!(r.content, "the db secret is ***\n");
    assert_eq!((r.masked, r.path.as_str()), (1, "notes.txt"));
    assert!(!serde_json::to_string(&r).unwrap().contains("\"size\""), "the raw size is not given");
    assert!(!serde_json::to_string(&r).unwrap().contains("/home/tester"));

    // Lo prohibido no pasa: directo, con `..`, por un enlace, ni `/etc/shadow`.
    for p in ["~/.ssh/authorized_keys", "/tmp/../home/tester/.ssh/authorized_keys", "innocent", "/etc/../etc/shadow", "sshdir/authorized_keys"] {
        let e = b.agent_download(&ctx, "app", p, "x").await.unwrap_err().to_string();
        println!("download {p} -> {e}");
        assert!(e.contains("rejected") && e.contains("path:"), "{p}: {e}");
        assert!(!e.contains("/home/tester") && !e.contains("target") && !e.contains("127.0.0.1"), "{e}");
    }
    let e = b.agent_download(&ctx, "app", "rand.bin", "x").await.unwrap_err().to_string();
    assert!(e.contains("binary"), "{e}");
    let e = b.agent_download(&ctx, "app", "nothing-here.txt", "x").await.unwrap_err().to_string();
    assert!(e.contains("no such file") && !e.contains("/home/tester"), "{e}");
    let e = b.agent_download(&ctx, "app", "/tmp", "x").await.unwrap_err().to_string();
    assert!(e.contains("folder"), "{e}");
    set_policy(&b, "app", Policy { mode: Mode::Guarded, files: true, max_file_kb: 1, ..Default::default() });
    let e = b.agent_download(&ctx, "app", "big.txt", "x").await.unwrap_err().to_string();
    assert!(e.contains("limit"), "{e}");
    set_policy(&b, "app", Policy { mode: Mode::Guarded, files: true, ..Default::default() });

    // Subir: nuevo, sin pisar lo que existe, y reemplazando con overwrite.
    let r = b.agent_upload(&ctx, "app", "up.txt", Some("hello\n"), None, false, "write").await.unwrap();
    assert!(!r.replaced && r.size == 6);
    assert_eq!(run("cat up.txt").await, "hello\n");
    let e = b.agent_upload(&ctx, "app", "up.txt", Some("again\n"), None, false, "write").await.unwrap_err().to_string();
    assert!(e.contains("already exists"), "{e}");
    // Reemplazar no escribe a traves de un enlace duro: el otro nombre queda como estaba.
    run("ln up.txt hard.txt").await;
    let r = b.agent_upload(&ctx, "app", "hard.txt", Some("replaced\n"), None, true, "write").await.unwrap();
    assert!(r.replaced);
    assert_eq!(run("cat hard.txt; cat up.txt").await, "replaced\nhello\n");
    // Los permisos del que se reemplaza quedan, y no quedan temporales.
    b.agent_upload(&ctx, "app", "script.sh", Some("#!/bin/sh\necho v2\n"), None, true, "update").await.unwrap();
    assert_eq!(run("stat -c %a script.sh; ./script.sh; ls -a | grep -c ethereon- || true").await, "750\nv2\n0\n");

    // Subir a lo prohibido: directo, con `..`, por una carpeta enlace, sobre un enlace.
    for p in ["~/.ssh/authorized_keys", "/tmp/../home/tester/.ssh/new", "sshdir/evil", "innocent"] {
        let e = b.agent_upload(&ctx, "app", p, Some("ssh-ed25519 AAAA evil"), None, true, "x").await.unwrap_err().to_string();
        println!("upload {p} -> {e}");
        assert!(e.contains("rejected") || e.contains("symbolic link"), "{p}: {e}");
    }
    set_policy(&b, "app", Policy { mode: Mode::Free, ..Default::default() });
    assert!(!run("cat .ssh/authorized_keys; ls .ssh").await.contains("evil"));
    set_policy(&b, "app", Policy { mode: Mode::Guarded, files: true, ..Default::default() });
    // Un secreto del vault no sale, ni escrito en el pedido.
    let e = b.agent_upload(&ctx, "app", "leak.txt", Some(&format!("token={VAULT_TOKEN}")), None, false, "x").await.unwrap_err().to_string();
    assert!(e.contains("secret stored in Ethereon") && !e.contains(VAULT_TOKEN), "{e}");
    // `***` encima de un archivo que existe (lo bajado con secretos tapados) no se sube en Guarded.
    let e = b.agent_upload(&ctx, "app", "up.txt", Some("db secret ***\n"), None, true, "x").await.unwrap_err().to_string();
    assert!(e.contains("***"), "{e}");

    // Desde esta PC: un archivo comun sube; el vault de Ethereon no.
    let local = dir.path().join("deploy.conf");
    std::fs::write(&local, "listen 8080\n").unwrap();
    let r = b.agent_upload(&ctx, "app", "/tmp/deploy.conf", None, Some(&local.to_string_lossy()), true, "deploy").await.unwrap();
    assert_eq!(r.size, 12);
    assert_eq!(run("cat /tmp/deploy.conf").await, "listen 8080\n");
    let vault = dir.path().join("data").join("vault.json");
    let e = b.agent_upload(&ctx, "app", "/tmp/v", None, Some(&vault.to_string_lossy()), false, "x").await.unwrap_err().to_string();
    assert!(e.contains("Ethereon's own data"), "{e}");

    // Solo lectura: baja, no sube.
    let r = b.agent_download(&ctx, "bastion", "/etc/hostname", "which box").await.unwrap();
    assert!(!r.content.trim().is_empty());
    let e = b.agent_upload(&ctx, "bastion", "/tmp/x", Some("x"), None, false, "x").await.unwrap_err().to_string();
    assert!(e.contains("inspect"), "{e}");

    // Aprobacion: la persona ve archivo, direccion y tamano; aprueba uno y rechaza otro.
    set_policy(&b, "app", Policy { mode: Mode::Approval, files: true, ..Default::default() });
    let bb = &b;
    // Si el pedido falla antes de llegar a la cola, no se queda esperando para siempre.
    let decide = |approve: bool| async move {
        for _ in 0..200 {
            if let Some(a) = bb.approvals().first().cloned() {
                bb.resolve(a.id, if approve { Decision::Approve } else { Decision::Reject { note: Some("not now".into()) } }).unwrap();
                return a;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("no approval request arrived");
    };
    let (r, a) = tokio::join!(b.agent_upload(&ctx, "app", "approved.txt", Some("ok\n"), None, true, "needs a file"), decide(true));
    r.unwrap();
    let f = a.file.expect("a file request");
    assert_eq!((f.direction, f.path.as_str(), f.size), (Direction::Upload, "approved.txt", 3));
    assert_eq!(a.reason, "needs a file");
    let (r, a) = tokio::join!(b.agent_download(&ctx, "app", "notes.txt", "read"), decide(false));
    assert!(r.unwrap_err().to_string().contains("rejected this transfer: not now"));
    assert_eq!(a.file.unwrap().direction, Direction::Download);

    // La auditoria tiene cada transferencia con tamano y hash del archivo crudo.
    let log = b.audit().search("download notes.txt", 10);
    let ok = log.iter().find(|e| e.decision == "allowed").unwrap();
    assert_eq!(ok.bytes, Some(36));
    assert_eq!(ok.output_sha256, ethereon_core::audit::sha256_hex(format!("the db secret is {VAULT_TOKEN}\n").as_bytes()));
    assert!(log.iter().any(|e| e.decision == "rejected"));
    let raw = std::fs::read_to_string(dir.path().join("data").join("audit.jsonl")).unwrap();
    assert!(!raw.contains(VAULT_TOKEN) && !raw.contains(PW));
    assert!(b.audit_verify().unwrap().is_ok());
    set_policy(&b, "app", Policy { mode: Mode::Free, ..Default::default() });
    run("rm -f innocent sshdir up.txt hard.txt script.sh big.txt rand.bin approved.txt /tmp/deploy.conf").await;
}

/// El servidor MCP por HTTP, como lo usa Claude Code.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "necesita los contenedores de tests/ssh-fixture"]
async fn mcp_over_http() {
    let key = std::fs::read_to_string(std::env::var("ETHEREON_TEST_KEY").expect("ETHEREON_TEST_KEY")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let b = Broker::new(dir.path().to_path_buf(), Arc::new(Quiet));
    b.create("master-password-1").unwrap();
    b.write(|d| {
        d.credentials.push(cred("k", CredentialKind::PrivateKey, &key));
        d.hosts.push(Host {
            name: "bastion".into(),
            hostname: "127.0.0.1".into(),
            port: 2222,
            user: "tester".into(),
            credential: "k".into(),
            policy: Some(Policy { mode: Mode::Inspect, ..Default::default() }),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    trust_all(&b, "bastion").await;
    let (_, token) = b.create_device("pc", None, vec![]).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = ethereon_core::mcp::router(b.clone()).into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let post = |body: serde_json::Value, auth: &str| {
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.to_string().len(),
            body
        );
        async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
            s.write_all(req.as_bytes()).await.unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).await.unwrap();
            out
        }
    };
    let init = post(serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}), &token).await;
    assert!(init.contains("mcp-session-id") && init.contains("\"ethereon\""), "{init}");
    let tools = post(serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), &token).await;
    assert!(tools.contains("list_hosts") && tools.contains("\"run\""));
    let run = post(
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"run","arguments":{"host":"bastion","command":"whoami","reason":"test"}}}),
        &token,
    )
    .await;
    println!("{}", run.lines().last().unwrap());
    assert!(run.contains("tester") && run.contains("exit_code"));

    // Archivos por MCP: las herramientas existen, list_hosts dice que el host las tiene, y
    // en solo lectura se baja (enmascarado) pero no se sube.
    assert!(tools.contains("\"download\"") && tools.contains("\"upload\""));
    set_policy(&b, "bastion", Policy { mode: Mode::Inspect, files: true, ..Default::default() });
    let call = |id: u32, name: &str, args: serde_json::Value| {
        post(serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}}), &token)
    };
    let hosts = call(5, "list_hosts", serde_json::json!({})).await;
    assert!(hosts.contains(r#"\"files\": true"#), "{hosts}");
    let down = call(6, "download", serde_json::json!({"host":"bastion","path":"/etc/hostname","reason":"which box"})).await;
    println!("{}", down.lines().last().unwrap());
    assert!(down.contains(r#"\"content\""#) && down.contains(r#""isError":false"#), "{down}");
    let up = call(7, "upload", serde_json::json!({"host":"bastion","path":"/tmp/x","content":"hi","reason":"x"})).await;
    assert!(up.contains("inspect mode") && up.contains(r#""isError":true"#), "{up}");
    let ssh = call(8, "download", serde_json::json!({"host":"bastion","path":"~/.ssh/authorized_keys","reason":"x"})).await;
    assert!(ssh.contains("path:.ssh") && !ssh.contains("/home/tester") && !ssh.contains("127.0.0.1"), "{ssh}");
    let bad = post(serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/list"}), "eth_wrong").await;
    assert!(bad.starts_with("HTTP/1.1 401"));
}

/// Pegar una imagen en una terminal SSH: queda en ~/.cache/ethereon/paste, solo para el
/// dueño, y cada pegado es un archivo nuevo.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "necesita los contenedores de tests/ssh-fixture"]
async fn paste_image() {
    let key = std::fs::read_to_string(std::env::var("ETHEREON_TEST_KEY").expect("ETHEREON_TEST_KEY")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let b = Broker::new(dir.path().to_path_buf(), Arc::new(Quiet));
    b.create("master-password-1").unwrap();
    let host = Host {
        name: "bastion".into(),
        hostname: "127.0.0.1".into(),
        port: 2222,
        user: "tester".into(),
        credential: "k".into(),
        ..Default::default()
    };
    b.write(|d| {
        d.credentials.push(cred("k", CredentialKind::PrivateKey, &key));
        d.hosts.push(host.clone());
        Ok(())
    })
    .unwrap();
    trust_all(&b, "bastion").await;
    let sftp = ethereon_core::files::Sftp::open(b.connection(&host).await.unwrap()).await.unwrap();
    let png = b"\x89PNG\r\n\x1a\nnot really";
    let path = sftp.paste_image(png).await.unwrap();
    println!("{path}");
    assert!(path.starts_with("/home/tester/.cache/ethereon/paste/paste-") && path.ends_with(".png"), "{path}");
    let s = sftp.session();
    assert_eq!(s.read(path.as_str()).await.unwrap(), png);
    assert_eq!(s.metadata(path.as_str()).await.unwrap().permissions.unwrap() & 0o777, 0o600);
    assert_eq!(s.metadata("/home/tester/.cache/ethereon/paste").await.unwrap().permissions.unwrap() & 0o777, 0o700);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_ne!(sftp.paste_image(png).await.unwrap(), path);

    // Un archivo soltado sobre la terminal: mismo lugar, nombre sin espacios ni rarezas.
    let local = dir.path().join("mi captura (1).png");
    std::fs::write(&local, png).unwrap();
    let up = sftp.paste_file(&local).await.unwrap();
    assert!(up.starts_with("/home/tester/.cache/ethereon/paste/paste-") && up.ends_with("-mi_captura__1_.png"), "{up}");
    assert_eq!(s.read(up.as_str()).await.unwrap(), png);
    assert_eq!(s.metadata(up.as_str()).await.unwrap().permissions.unwrap() & 0o777, 0o600);
    assert!(sftp.paste_file(dir.path()).await.is_err(), "una carpeta no se sube");
}

/// Un host del fixture en esta PC: el bastion (2222) o el viejo (2223).
async fn local_host(b: &Broker, port: u16) -> Host {
    let key = std::fs::read_to_string(std::env::var("ETHEREON_TEST_KEY").expect("ETHEREON_TEST_KEY")).unwrap();
    let host = Host {
        name: format!("h{port}"),
        hostname: "127.0.0.1".into(),
        port,
        user: "tester".into(),
        credential: "k".into(),
        ..Default::default()
    };
    b.write(|d| {
        d.credentials.retain(|c| c.id != "k");
        d.credentials.push(cred("k", CredentialKind::PrivateKey, &key));
        d.hosts.push(host.clone());
        Ok(())
    })
    .unwrap();
    trust_all(b, &host.name).await;
    host
}

/// Reemplazar un archivo del servidor, con el paso atomico de OpenSSH y sin el (el servidor viejo
/// no lo ofrece): queda el nuevo con los permisos del de antes y nada mas en la carpeta; y si el
/// nuevo no se puede poner, el de antes sigue.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "necesita los contenedores de tests/ssh-fixture"]
async fn replace_never_loses_the_old_file() {
    use ethereon_core::transfer;
    let dir = tempfile::tempdir().unwrap();
    let b = Broker::new(dir.path().to_path_buf(), Arc::new(Quiet));
    b.create("master-password-1").unwrap();
    for port in [2222, 2223] {
        let host = local_host(&b, port).await;
        let conn = b.connection(&host).await.unwrap();
        let sh = |cmd: &'static str| {
            let conn = conn.clone();
            async move {
                let r = ethereon_core::ssh::exec(&conn, cmd, None, std::time::Duration::from_secs(20), 1 << 20).await.unwrap();
                String::from_utf8_lossy(&r.stdout).to_string()
            }
        };
        sh("rm -rf rep; mkdir rep; echo old > rep/a.conf; chmod 640 rep/a.conf").await;
        let sftp = ethereon_core::files::Sftp::open(conn.clone()).await.unwrap();
        // El fixture es lo que dice ser: el comun falla si el destino existe.
        sh("echo x > rep/x; echo y > rep/y").await;
        assert!(sftp.session().rename("rep/x", "rep/y").await.is_err());
        sh("rm rep/x rep/y").await;

        let (_, _, plan) = transfer::locate_upload(sftp.session(), "rep/a.conf").await.unwrap();
        let plan = plan.unwrap();
        transfer::write_replace(&sftp, &plan, b"new\n").await.unwrap();
        assert_eq!(sh("cat rep/a.conf; stat -c %a rep/a.conf; ls -A rep").await, "new\n640\na.conf\n", "{port}");

        // El temporal desaparece antes de ponerlo: falla, y el de antes esta como estaba.
        assert!(sftp.replace("rep/gone", "rep/a.conf").await.is_err());
        assert_eq!(sh("cat rep/a.conf; ls -A rep").await, "new\na.conf\n", "{port}");
        sh("rm -rf rep").await;
    }
}

/// Copiar una carpeta con un enlace que vuelve a ella y otro que no lleva a nada: termina, trae lo
/// demas (tambien lo que hay del otro lado de un enlace) y dice cuales faltaron. Y un comando que
/// escribe sin parar se corta mucho antes del tiempo limite.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "necesita los contenedores de tests/ssh-fixture"]
async fn links_and_floods_end() {
    use ethereon_core::remote::{Remote, Scp};
    use ethereon_core::{files::Sftp, ssh::exec, Error};
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let b = Broker::new(dir.path().join("data"), Arc::new(Quiet));
    b.create("master-password-1").unwrap();
    let no = std::sync::atomic::AtomicBool::new(false);
    let quiet = |_: u64, _: &str| {};
    let mut both = Vec::new();
    for port in [2222, 2223] {
        let conn = b.connection(&local_host(&b, port).await).await.unwrap();
        let make = "rm -rf lnk; mkdir -p lnk/a/sub lnk/other; echo 1 > lnk/a/f; echo 2 > lnk/other/g; ln -s .. lnk/a/sub/up; ln -s ../other lnk/a/out; ln -s nowhere lnk/a/lost";
        exec(&conn, make, None, Duration::from_secs(20), 1 << 20).await.unwrap();
        let r = Remote::Sftp(Sftp::open(conn.clone()).await.unwrap());
        let into = dir.path().join(format!("got{port}"));
        std::fs::create_dir_all(&into).unwrap();
        let e = r.download("lnk/a", &into, &quiet, &no).await.unwrap_err();
        assert!(matches!(&e, Error::Partial(m) if m.contains("sub/up") && m.contains("a/lost") && !m.contains("a/out")), "{port}: {e}");
        assert_eq!(std::fs::read(into.join("a/out/g")).unwrap(), b"2\n");
        assert_eq!(std::fs::read(into.join("a/f")).unwrap(), b"1\n");
        assert!(!into.join("a/sub/up").exists() && !into.join("a/lost").exists());
        both.push((r, conn));
    }
    let to = |conn| async move { String::from_utf8(exec(conn, "cd lnk/to && find . | sort | tr '\\n' ' '; rm -rf ../to; mkdir ../to", None, Duration::from_secs(20), 1 << 20).await.unwrap().stdout).unwrap() };
    let conn = &both[1].1;
    to(conn).await;
    exec(conn, "mkdir -p lnk/to", None, Duration::from_secs(20), 1 << 20).await.unwrap();
    assert!(matches!(both[0].0.copy_to(&both[1].0, "lnk/a", "lnk/to", &quiet, &no).await, Err(Error::Partial(_))));
    let tree = "./a ./a/f ./a/out ./a/out/g ./a/sub ";
    assert_eq!(to(conn).await.trim_start_matches(". "), tree);
    // Por SCP se baja y se sube: lo que falto al bajar se dice al final.
    assert!(matches!(both[0].0.copy_to(&Remote::Scp(Scp::new(conn.clone())), "lnk/a", "lnk/to", &quiet, &no).await, Err(Error::Partial(_))));
    assert_eq!(to(conn).await.trim_start_matches(". "), tree);

    let start = std::time::Instant::now();
    let r = exec(conn, "yes", None, Duration::from_secs(120), 64 * 1024).await.unwrap();
    assert!(r.truncated && !r.timed_out && r.stdout.len() == 64 * 1024);
    assert!(start.elapsed() < Duration::from_secs(60), "{:?}", start.elapsed());
    // Uno que escribe mucho pero termina, termina.
    let r = exec(conn, "yes | head -c 3000000; exit 7", None, Duration::from_secs(60), 64 * 1024).await.unwrap();
    assert!(r.truncated && r.exit_code == Some(7));
}

/// Las transferencias de la persona (subir, bajar, de un servidor a otro) al reemplazar un archivo
/// grande: cancelar deja el de antes entero, y al terminar queda el nuevo con los permisos y el
/// enlace de antes. En los dos servidores.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "necesita los contenedores de tests/ssh-fixture"]
async fn person_replaces_files() {
    use ethereon_core::files::Sftp;
    use ethereon_core::remote::Remote;
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let b = Broker::new(dir.path().join("data"), Arc::new(Quiet));
    b.create("master-password-1").unwrap();
    let big = vec![b'n'; 700 * 1024];
    let local = dir.path().join("sent");
    std::fs::create_dir_all(local.join("sub")).unwrap();
    std::fs::write(local.join("big.bin"), &big).unwrap();
    std::fs::write(local.join("sub/small.txt"), b"new small\n").unwrap();
    let no = AtomicBool::new(false);
    let quiet = |_: u64, _: &str| {};
    let mut both = Vec::new();
    for port in [2222, 2223] {
        let host = local_host(&b, port).await;
        let conn = b.connection(&host).await.unwrap();
        let sh = |cmd: &'static str| {
            let conn = conn.clone();
            async move {
                let r = ethereon_core::ssh::exec(&conn, cmd, None, std::time::Duration::from_secs(20), 1 << 20).await.unwrap();
                String::from_utf8_lossy(&r.stdout).trim().to_string()
            }
        };
        let r = Remote::Sftp(Sftp::open(conn.clone()).await.unwrap());
        // `big.bin` es un enlace a un archivo con otros permisos; `small.txt` tiene otro nombre (enlace duro).
        sh("rm -rf per; mkdir -p per/sent/sub per/real; echo old > per/real/b; chmod 640 per/real/b; ln -s ../real/b per/sent/big.bin; \
            echo old > per/sent/sub/small.txt; ln per/sent/sub/small.txt per/real/hard")
            .await;
        let state = "cd per; head -c 3 sent/big.bin; echo; wc -c < real/b; stat -c %a real/b; test -L sent/big.bin && echo link; cat real/hard; find . -name '*ethereon-*' | wc -l";

        let cancel = AtomicBool::new(false);
        let stop = |_: u64, f: &str| cancel.store(f == "big.bin", Ordering::Relaxed);
        let e = r.upload(&local.join("big.bin"), "per/sent", &stop, &cancel).await.unwrap_err();
        assert!(e.to_string().contains("cancelled"), "{e}");
        assert_eq!(sh(state).await, "old\n4\n640\nlink\nold\n0", "{port}: cancelar deja el de antes");
        r.upload(&local, "per", &quiet, &no).await.unwrap();
        assert_eq!(sh(state).await, "nnn\n716800\n640\nlink\nnew small\n0", "{port}: reemplaza lo que hay del otro lado del enlace");

        // Bajar encima de uno que ya esta.
        let into = dir.path().join(format!("got{port}"));
        std::fs::create_dir_all(into.join("sent")).unwrap();
        std::fs::write(into.join("sent/big.bin"), b"mine").unwrap();
        cancel.store(false, Ordering::Relaxed);
        assert!(r.download("per/sent/big.bin", &into.join("sent"), &stop, &cancel).await.is_err());
        assert_eq!(std::fs::read(into.join("sent/big.bin")).unwrap(), b"mine");
        r.download("per/sent", &into, &quiet, &no).await.unwrap();
        assert!(std::fs::read(into.join("sent/big.bin")).unwrap() == big);
        assert_eq!(std::fs::read(into.join("sent/sub/small.txt")).unwrap(), b"new small\n");
        assert_eq!(std::fs::read_dir(into.join("sent")).unwrap().count(), 2);
        both.push((r, conn));
    }
    // Por SCP, lo mismo: el de antes vuelve si se cancela.
    {
        let conn = both[0].1.clone();
        let sh = |cmd: &'static str| {
            let conn = conn.clone();
            async move { String::from_utf8_lossy(&ethereon_core::ssh::exec(&conn, cmd, None, std::time::Duration::from_secs(20), 1 << 20).await.unwrap().stdout).trim().to_string() }
        };
        let r = Remote::Scp(ethereon_core::remote::Scp::new(conn.clone()));
        sh("mkdir -p per/scp/sent/sub; echo old > per/real/s; chmod 750 per/real/s; ln -s ../../real/s per/scp/sent/big.bin; mkdir per/ro; echo keep > per/ro/big.bin; chmod 444 per/ro/big.bin").await;
        let cancel = AtomicBool::new(false);
        let stop = |_: u64, f: &str| cancel.store(f == "big.bin", Ordering::Relaxed);
        assert!(r.upload(&local, "per/scp", &stop, &cancel).await.is_err());
        let state = "cd per; cat real/s | head -c 3; echo; wc -c < real/s; stat -c %a real/s; test -L scp/sent/big.bin && echo link; ls -A scp/sent";
        assert_eq!(sh(state).await, "old\n4\n750\nlink\nbig.bin\nsub");
        r.upload(&local, "per/scp", &quiet, &no).await.unwrap();
        assert_eq!(sh(state).await, "nnn\n716800\n750\nlink\nbig.bin\nsub");
        // Uno que no se puede escribir queda como estaba, sin copias al lado.
        assert!(r.upload(&local.join("big.bin"), "per/ro", &quiet, &no).await.is_err());
        assert_eq!(sh("cat per/ro/big.bin; ls -A per/ro").await, "keep\nbig.bin");
        // Uno nuevo cancelado no queda a medias.
        cancel.store(false, Ordering::Relaxed);
        assert!(r.upload(&local.join("big.bin"), "per/real", &stop, &cancel).await.is_err());
        assert_eq!(sh("test -e per/real/big.bin && echo si || echo no").await, "no");
        // Bajar.
        let into = dir.path().join("scp");
        std::fs::create_dir_all(into.join("sent")).unwrap();
        std::fs::write(into.join("sent/big.bin"), b"mine").unwrap();
        cancel.store(false, Ordering::Relaxed);
        assert!(r.download("per/scp/sent", &into, &stop, &cancel).await.is_err());
        assert_eq!(std::fs::read(into.join("sent/big.bin")).unwrap(), b"mine");
        r.download("per/scp/sent", &into, &quiet, &no).await.unwrap();
        assert!(std::fs::read(into.join("sent/big.bin")).unwrap() == big);
    }
    // De un servidor al otro.
    let sh = |i: usize, cmd: &'static str| {
        let conn = both[i].1.clone();
        async move { String::from_utf8_lossy(&ethereon_core::ssh::exec(&conn, cmd, None, std::time::Duration::from_secs(20), 1 << 20).await.unwrap().stdout).trim().to_string() }
    };
    sh(1, "rm -rf per/sent; mkdir per/sent; echo old > per/sent/big.bin").await;
    let cancel = AtomicBool::new(false);
    let stop = |_: u64, f: &str| cancel.store(f == "big.bin", Ordering::Relaxed);
    assert!(both[0].0.copy_to(&both[1].0, "per/sent/big.bin", "per/sent", &stop, &cancel).await.is_err());
    assert_eq!(sh(1, "cat per/sent/big.bin; ls -A per/sent").await, "old\nbig.bin");
    both[0].0.copy_to(&both[1].0, "per/sent", "per", &quiet, &no).await.unwrap();
    assert_eq!(sh(1, "wc -c < per/sent/big.bin; cat per/sent/sub/small.txt; ls -A per/sent").await, "716800\nnew small\nbig.bin\nsub");
    for i in [0, 1] {
        sh(i, "rm -rf per").await;
    }
}

/// Un servidor que solo acepta los intercambios de claves de un F5 (ECDH NIST y los de
/// SHA-1, en el puerto 2223 del fixture): se conecta con ecdh-sha2-nistp256.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "necesita los contenedores de tests/ssh-fixture"]
async fn legacy_kex() {
    let key = std::fs::read_to_string(std::env::var("ETHEREON_TEST_KEY").expect("ETHEREON_TEST_KEY")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let b = Broker::new(dir.path().to_path_buf(), Arc::new(Quiet));
    b.create("master-password-1").unwrap();
    b.write(|d| {
        d.credentials.push(cred("k", CredentialKind::PrivateKey, &key));
        d.hosts.push(Host {
            name: "f5".into(),
            hostname: "127.0.0.1".into(),
            port: 2223,
            user: "tester".into(),
            credential: "k".into(),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    trust_all(&b, "f5").await;
    assert!(b.test_host("f5").await.unwrap().is_none());
}

/// Varias direcciones por host: gana la primera que contesta con la huella confirmada. Una
/// direccion muerta no hace esperar, y una que muestra otra huella (otra maquina con la
/// misma IP en otra red) pierde contra la buena.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "necesita los contenedores de tests/ssh-fixture"]
async fn alt_addrs() {
    use std::time::{Duration, Instant};
    let key = std::fs::read_to_string(std::env::var("ETHEREON_TEST_KEY").expect("ETHEREON_TEST_KEY")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let b = Broker::new(dir.path().to_path_buf(), Arc::new(Quiet));
    b.create("master-password-1").unwrap();
    // 192.0.2.1 es de documentacion: no contesta nadie (como la IP de la LAN fuera de casa).
    let dead = "192.0.2.1";
    b.write(|d| {
        d.credentials.push(cred("k", CredentialKind::PrivateKey, &key));
        d.credentials.push(cred("pw", CredentialKind::Password, PW));
        d.hosts.push(Host {
            name: "nas".into(),
            hostname: dead.into(),
            port: 22,
            alt_addrs: vec!["127.0.0.1:2222".into()],
            user: "tester".into(),
            credential: "k".into(),
            policy: Some(Policy { mode: Mode::Guarded, ..Default::default() }),
            ..Default::default()
        });
        d.hosts.push(Host { name: "bastion".into(), hostname: "127.0.0.1".into(), port: 2222, user: "tester".into(), credential: "k".into(), ..Default::default() });
        // Detras del bastion: la principal no existe, la alternativa si.
        d.hosts.push(Host {
            name: "app".into(),
            hostname: "nowhere.invalid".into(),
            port: 22,
            alt_addrs: vec!["target".into()],
            user: "tester".into(),
            credential: "pw".into(),
            jump: vec!["bastion".into()],
            policy: Some(Policy { mode: Mode::Guarded, ..Default::default() }),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();

    // La huella se pide sin esperar a la direccion muerta, y queda en la principal.
    let t = Instant::now();
    trust_all(&b, "nas").await;
    assert!(t.elapsed() < Duration::from_secs(10), "waited {:?}", t.elapsed());
    assert!(b.read(|d| d.known_hosts.iter().any(|k| k.addr == format!("{dead}:22"))).unwrap());
    b.drop_connections().await;
    let t = Instant::now();
    assert!(b.test_host("nas").await.unwrap().is_none());
    assert!(t.elapsed() < Duration::from_secs(10), "waited {:?}", t.elapsed());
    let (_, token) = b.create_device("test-pc", Some(1), vec![]).unwrap();
    let ctx = b.authenticate(&token, "127.0.0.1", "s1").unwrap();
    assert_eq!(b.agent_run(&ctx, "nas", "echo hi", false, "check").await.unwrap().stdout.trim(), "hi");

    // Otra maquina en una de las direcciones (aca, una huella confirmada que no es la suya):
    // pierde contra la buena...
    b.write(|d| {
        d.known_hosts.push(KnownHost { addr: "127.0.0.1:2223".into(), fingerprint: "SHA256:another-machine".into(), algorithm: "ssh-ed25519".into() });
        d.hosts.iter_mut().find(|h| h.name == "nas").unwrap().alt_addrs = vec!["127.0.0.1:2223".into(), "127.0.0.1:2222".into()];
        Ok(())
    })
    .unwrap();
    b.drop_connections().await;
    assert!(b.test_host("nas").await.unwrap().is_none());
    // ...y si es la unica que contesta, se bloquea y se avisa con esa direccion.
    b.write(|d| {
        d.hosts.iter_mut().find(|h| h.name == "nas").unwrap().alt_addrs = vec!["127.0.0.1:2223".into()];
        Ok(())
    })
    .unwrap();
    b.drop_connections().await;
    match b.test_host("nas").await.unwrap() {
        Some(SshError::HostKeyChanged { addr, .. }) => assert_eq!(addr, "127.0.0.1:2223"),
        other => panic!("{other:?}"),
    }

    // A traves de un bastion tambien se prueban todas.
    trust_all(&b, "bastion").await;
    trust_all(&b, "app").await;
    assert!(b.test_host("app").await.unwrap().is_none());
    assert_eq!(b.agent_run(&ctx, "app", "hostname", false, "check").await.unwrap().exit_code, Some(0));
}

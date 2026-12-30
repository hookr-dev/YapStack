// SPDX-License-Identifier: AGPL-3.0-only
//! The relay under test, reached through Docker for what its API doesn't show: its database,
//! its storage, its log and its clock.

use std::io::Write as _;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;

/// The clock file of a relay started by [`Relay::start_own`].
const CLOCK: &str = "/tmp/clock";

pub struct Relay {
    pub url: String,
    project: String,
    /// Set for a relay this test started, and removes again.
    own: Option<Own>,
}

/// One container of a relay this test started, ready to be killed.
pub struct KillSwitch(String);

impl KillSwitch {
    pub fn pull(&self) -> Result<(), String> {
        docker(&["kill", &self.0]).map(|_| ())
    }
}

struct Own {
    compose: Vec<String>,
    image: String,
}

/// The relay's `/health` says nothing about the storage. For a moment after it starts, connections
/// to it are accepted and dropped, and an upload that fails then waits for the next Retry.
fn wait_for_storage(container: &str) -> Result<(), String> {
    let address = docker(&["port", container, "9000/tcp"])?;
    let address = address.lines().next().unwrap_or_default();
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        // Any answer will do: without a signature it refuses this.
        let answers = Command::new("/usr/bin/curl")
            .args(["-q", "-sS", "-m", "2", &format!("http://{address}/")])
            .output()
            .is_ok_and(|o| o.status.success());
        if answers {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!("no storage answers at {address}"))
}

impl Relay {
    /// The running relay at `address`, found by the port its container publishes.
    pub fn at(address: &str) -> Result<Relay, String> {
        let url = address.trim_end_matches('/').to_string();
        let port = ["http://localhost:", "http://127.0.0.1:"]
            .iter()
            .find_map(|host| url.strip_prefix(host))
            .and_then(|port| port.parse::<u16>().ok())
            .ok_or("the relay address must be http://localhost:<port>")?;
        let project = docker(&[
            "ps",
            "--filter",
            &format!("publish={port}"),
            "--format",
            "{{.Label \"com.docker.compose.project\"}}",
        ])?;
        if project.is_empty() || project.contains('\n') {
            return Err(format!(
                "no single Docker Compose relay publishes port {port}"
            ));
        }
        let relay = Relay {
            url,
            project,
            own: None,
        };
        relay.wait_until_up()?;
        Ok(relay)
    }

    /// Start a separate, empty relay with the same images as `like`, on free ports of this
    /// machine only. Its clock can be moved ([`Relay::set_clock`]). Dropping it removes its
    /// containers, volumes and image.
    pub fn start_own(like: &Relay, dir: &Path) -> Result<Relay, String> {
        let server = like.container("server")?;
        let image = docker(&["inspect", &server, "--format", "{{.Image}}"])?;
        let files = docker(&[
            "inspect",
            &server,
            "--format",
            "{{index .Config.Labels \"com.docker.compose.project.config_files\"}}",
        ])?;
        let ports: Vec<u16> = free_ports(3)?;
        let project = format!("yapstack-e2e-{}-{}", std::process::id(), ports[0]);
        let tag = format!("{project}:clock");
        // The relay's own image plus a library that lets the test move its clock.
        let base = format!("{project}:base");
        docker(&["tag", &image, &base])?;
        let built = docker_with_input(
            &["build", "-q", "-t", &tag, "-"],
            format!(
                "FROM {base}\n\
                 USER root\n\
                 RUN apt-get update && apt-get install -y --no-install-recommends faketime \
                 && ln -s /usr/lib/*/faketime/libfaketime.so.1 /usr/local/lib/clock.so \
                 && echo +0 > {CLOCK} && chown yapstack {CLOCK}\n\
                 USER yapstack\n"
            )
            .as_bytes(),
        );
        docker(&["rmi", &base])?;
        built?;

        let env_file = dir.join(format!("{project}.env"));
        let secret = || uuid::Uuid::new_v4().simple().to_string();
        std::fs::write(
            &env_file,
            format!(
                "POSTGRES_USER=yapstack\nPOSTGRES_PASSWORD={}\nPOSTGRES_DB=yapstack\n\
                 YAPSTACK_APP_PASSWORD={}\nJWT_SECRET={}{}\nSERVER_PEPPER={}{}\n\
                 MINIO_ROOT_USER=yapstack\nMINIO_ROOT_PASSWORD={}\nMINIO_BUCKET=yapstack\n\
                 YAPSTACK_HTTP_PORT=127.0.0.1:{}\nMINIO_API_PORT=127.0.0.1:{}\n\
                 MINIO_CONSOLE_PORT={}\nMINIO_PUBLIC_ENDPOINT=http://localhost:{}\n",
                secret(),
                secret(),
                secret(),
                secret(),
                secret(),
                secret(),
                secret(),
                ports[0],
                ports[1],
                ports[2],
                ports[1],
            ),
        )
        .map_err(|e| e.to_string())?;
        let overrides = dir.join(format!("{project}.yml"));
        std::fs::write(
            &overrides,
            format!(
                "services:\n  migrate:\n    image: {tag}\n  server:\n    image: {tag}\n    \
                 environment:\n      LD_PRELOAD: /usr/local/lib/clock.so\n      \
                 FAKETIME_TIMESTAMP_FILE: {CLOCK}\n      FAKETIME_NO_CACHE: \"1\"\n      \
                 FAKETIME_DONT_FAKE_MONOTONIC: \"1\"\n"
            ),
        )
        .map_err(|e| e.to_string())?;
        let mut compose: Vec<String> = ["compose", "-p", &project, "--env-file"]
            .map(str::to_string)
            .to_vec();
        compose.push(env_file.display().to_string());
        for file in files.split(',').chain([&*overrides.to_string_lossy()]) {
            compose.extend(["-f".to_string(), file.to_string()]);
        }
        let relay = Relay {
            url: format!("http://localhost:{}", ports[0]),
            project,
            own: Some(Own {
                compose,
                image: tag,
            }),
        };
        relay.compose(&["up", "-d", "--no-build"])?;
        relay.require_loopback_ports()?;
        relay.wait_until_up()?;
        Ok(relay)
    }

    fn compose(&self, args: &[&str]) -> Result<String, String> {
        let own = self
            .own
            .as_ref()
            .ok_or("this relay is not ours to change")?;
        let mut all: Vec<&str> = own.compose.iter().map(String::as_str).collect();
        all.extend(args);
        docker(&all)
    }

    fn require_loopback_ports(&self) -> Result<(), String> {
        for service in ["server", "minio"] {
            let ports = docker(&["port", &self.container(service)?])?;
            if let Some(open) = ports.lines().find(|l| !l.contains("-> 127.0.0.1:")) {
                return Err(format!("{service} is reachable from outside: {open}"));
            }
        }
        Ok(())
    }

    fn container(&self, service: &str) -> Result<String, String> {
        let id = docker(&[
            "ps",
            "-aq",
            "--filter",
            &format!("label=com.docker.compose.project={}", self.project),
            "--filter",
            &format!("label=com.docker.compose.service={service}"),
        ])?;
        if id.is_empty() || id.contains('\n') {
            return Err(format!(
                "{} has no single {service} container",
                self.project
            ));
        }
        Ok(id)
    }

    pub fn wait_until_up(&self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(120);
        let health = format!("{}/health", self.url);
        while Instant::now() < deadline {
            let up = Command::new("/usr/bin/curl")
                .args(["-q", "-fsS", "-m", "2", &health])
                .output()
                .is_ok_and(|o| o.status.success());
            if up {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Err(format!("no relay answers at {}", self.url))
    }

    /// End a service without letting it finish what it's doing.
    pub fn kill(&self, service: &str) -> Result<(), String> {
        self.own.as_ref().ok_or("this relay is not ours to stop")?;
        docker(&["kill", &self.container(service)?]).map(|_| ())
    }

    /// [`Relay::kill`] with the container looked up now, so pulling it later is one Docker call.
    pub fn kill_switch(&self, service: &str) -> Result<KillSwitch, String> {
        self.own.as_ref().ok_or("this relay is not ours to stop")?;
        Ok(KillSwitch(self.container(service)?))
    }

    pub fn start(&self, service: &str) -> Result<(), String> {
        let container = self.container(service)?;
        docker(&["start", &container])?;
        if service == "minio" {
            wait_for_storage(&container)?;
        }
        self.wait_until_up()
    }

    /// Move the relay's clock ahead, for example by `+20m`. Only ahead: see
    /// [`Relay::reset_clock`], which every scenario that uses this ends with.
    pub fn set_clock(&self, offset: &str) -> Result<(), String> {
        self.own.as_ref().ok_or("this relay's clock is not ours")?;
        let server = self.container("server")?;
        docker(&[
            "exec",
            &server,
            "sh",
            "-c",
            &format!("echo {offset} > {CLOCK}"),
        ])
        .map(|_| ())
    }

    /// Back to the real time, with a restart: hyper keeps the `Date` it last sent until the clock
    /// has passed it, so after a step back the relay would send the later time for as long as
    /// the step was, and the next scenario's tokens would look run out.
    pub fn reset_clock(&self) -> Result<(), String> {
        self.set_clock("+0")?;
        self.kill("server")?;
        self.start("server")?;
        let ahead = self.date()? - chrono::Utc::now().timestamp();
        if ahead.abs() > 5 {
            return Err(format!("the relay's Date is still {ahead} s off"));
        }
        Ok(())
    }

    /// The `Date` of an answer, in Unix seconds.
    fn date(&self) -> Result<i64, String> {
        let health = format!("{}/health", self.url);
        let out = Command::new("/usr/bin/curl")
            .args(["-q", "-fsS", "-m", "5", "-o", "/dev/null"])
            .args(["-w", "%header{date}", &health])
            .output()
            .map_err(|e| e.to_string())?;
        let date = String::from_utf8_lossy(&out.stdout);
        chrono::DateTime::parse_from_rfc2822(&date)
            .map(|d| d.timestamp())
            .map_err(|e| format!("the relay's Date {date:?}: {e}"))
    }

    /// Remove everything and start again empty, at the same address.
    pub fn wipe(&self) -> Result<(), String> {
        self.compose(&["down", "-v"])?;
        self.compose(&["up", "-d", "--no-build"])?;
        self.wait_until_up()
    }

    /// Take the relay away for good, keeping nothing.
    pub fn remove(&self) -> Result<(), String> {
        self.compose(&["down", "-v", "--remove-orphans"])
            .map(|_| ())
    }

    /// Copy the database and the storage, as the backup runbook in docs/self-hosting.md says.
    pub fn back_up(&self) -> Result<Backup, String> {
        Ok(Backup {
            database: self.dump()?,
            storage: self.storage()?,
        })
    }

    /// Put both stores back with the relay stopped, then start it.
    pub fn restore(&self, backup: &Backup) -> Result<(), String> {
        self.kill("server")?;
        let postgres = self.container("postgres")?;
        for sql in [
            "DROP DATABASE \\\"$POSTGRES_DB\\\" WITH (FORCE)",
            "CREATE DATABASE \\\"$POSTGRES_DB\\\"",
        ] {
            docker(&[
                "exec",
                &postgres,
                "sh",
                "-c",
                &format!("psql -U \"$POSTGRES_USER\" -d postgres -qc \"{sql}\""),
            ])?;
        }
        docker_with_input(
            &[
                "exec",
                "-i",
                &postgres,
                "sh",
                "-c",
                "psql -U \"$POSTGRES_USER\" -d \"$POSTGRES_DB\" -q -v ON_ERROR_STOP=1",
            ],
            &backup.database,
        )?;
        self.compose(&["rm", "-sfv", "minio"])?;
        docker(&["volume", "rm", &format!("{}_minio-data", self.project)])?;
        self.compose(&["create", "--no-build", "minio"])?;
        docker_with_input(
            &["cp", "-", &format!("{}:/", self.container("minio")?)],
            &backup.storage,
        )?;
        docker(&["start", &self.container("minio")?])?;
        self.start("server")
    }

    /// One query on the relay's database, unaligned: fields split by `|`, one row per line.
    pub fn sql(&self, query: &str) -> Result<String, String> {
        docker(&[
            "exec",
            "-e",
            &format!("QUERY={query}"),
            &self.container("postgres")?,
            "sh",
            "-c",
            "psql -U \"$POSTGRES_USER\" -d \"$POSTGRES_DB\" -v ON_ERROR_STOP=1 -Atc \"$QUERY\"",
        ])
    }

    pub fn number(&self, query: &str) -> Result<i64, String> {
        let text = self.sql(query)?;
        text.parse().map_err(|_| format!("{query}: {text:?}"))
    }

    /// The whole database as SQL text. Binary columns are in hex.
    pub fn dump(&self) -> Result<Vec<u8>, String> {
        docker_bytes(
            &[
                "exec",
                &self.container("postgres")?,
                "sh",
                "-c",
                "pg_dump -U \"$POSTGRES_USER\" \"$POSTGRES_DB\"",
            ],
            None,
        )
    }

    /// Every file the storage service keeps, as a tar archive.
    pub fn storage(&self) -> Result<Vec<u8>, String> {
        docker_bytes(
            &["cp", &format!("{}:/data", self.container("minio")?), "-"],
            None,
        )
    }

    /// Whether the storage has the encrypted file with this hash.
    pub fn stores_object(&self, hash: &str) -> Result<bool, String> {
        let found = docker(&[
            "exec",
            &self.container("minio")?,
            "sh",
            "-c",
            &format!("ls -d /data/*/tenants/*/blobs/{hash} 2>/dev/null || true"),
        ])?;
        Ok(!found.is_empty())
    }

    /// The relay process's own log, both streams.
    pub fn log(&self) -> Result<Vec<u8>, String> {
        let out = Command::new("docker")
            .args(["logs", &self.container("server")?])
            .output()
            .map_err(|e| e.to_string())?;
        Ok([out.stdout, out.stderr].concat())
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        if let Some(own) = &self.own {
            if let Err(e) = self.remove() {
                eprintln!("could not remove {}: {e}", self.project);
            }
            let _ = docker(&["rmi", &own.image]);
        }
    }
}

pub struct Backup {
    database: Vec<u8>,
    storage: Vec<u8>,
}

/// The first of `secrets` that `haystack` holds, as it is, in hex (how the database dump shows
/// binary columns) or in base64 at any alignment. Returns its name and the form.
pub fn find_readable<'a>(
    haystack: &[u8],
    secrets: &'a [(String, Vec<u8>)],
) -> Option<(&'a str, &'static str)> {
    let mut needles: Vec<(&str, &'static str, Vec<u8>)> = Vec::new();
    for (name, secret) in secrets {
        let hex: String = secret.iter().map(|b| format!("{b:02x}")).collect();
        needles.push((name, "plain", secret.clone()));
        needles.push((name, "hex", hex.into_bytes()));
        for skip in 0..3 {
            // Only the whole groups, which don't depend on the bytes around the secret.
            let whole = &secret[skip..][..(secret.len() - skip) / 3 * 3];
            let coded = base64::engine::general_purpose::STANDARD.encode(whole);
            needles.push((name, "base64", coded.into_bytes()));
        }
    }
    let start = |bytes: &[u8]| usize::from(bytes[0]) << 8 | usize::from(bytes[1]);
    let mut starts = vec![false; 1 << 16];
    for (_, _, needle) in &needles {
        starts[start(needle)] = true;
    }
    let candidates =
        (0..haystack.len().saturating_sub(1)).filter(|&i| starts[start(&haystack[i..])]);
    for at in candidates {
        for (name, form, needle) in &needles {
            if haystack[at..].starts_with(needle) {
                return Some((name, form));
            }
        }
    }
    None
}

fn free_ports(n: usize) -> Result<Vec<u16>, String> {
    // Held together, so they differ.
    let listeners: Vec<TcpListener> = (0..n)
        .map(|_| TcpListener::bind("127.0.0.1:0"))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    listeners
        .iter()
        .map(|l| l.local_addr().map(|a| a.port()).map_err(|e| e.to_string()))
        .collect()
}

fn docker(args: &[&str]) -> Result<String, String> {
    docker_bytes(args, None).map(|out| String::from_utf8_lossy(&out).trim().to_string())
}

fn docker_with_input(args: &[&str], input: &[u8]) -> Result<String, String> {
    docker_bytes(args, Some(input)).map(|out| String::from_utf8_lossy(&out).trim().to_string())
}

fn docker_bytes(args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let mut child = Command::new("docker")
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("docker: {e}"))?;
    let stdin = child.stdin.take();
    let out = std::thread::scope(|scope| {
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            scope.spawn(move || {
                let _ = stdin.write_all(input);
            });
        }
        child.wait_with_output()
    })
    .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "docker {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

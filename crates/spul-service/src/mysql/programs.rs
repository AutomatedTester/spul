//! The programs of a MySQL or MariaDB server, and how each is run.

use std::env::consts::EXE_SUFFIX;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use spul_protocol::tool::ToolResult;
use tokio::process::Command;

use super::{internal, option, system, Flavour, USER};

/// Where the programs of one installed server are.
#[derive(Debug, Clone)]
pub(super) struct Programs {
    pub(super) flavour: Flavour,
    server: PathBuf,
    client: PathBuf,
}

impl Flavour {
    /// The variable that names the directory of its programs.
    fn variable(self) -> &'static str {
        match self {
            Flavour::Mysql => "SPUL_MYSQL_BIN",
            Flavour::Mariadb => "SPUL_MARIADB_BIN",
        }
    }

    /// The names its server goes by.
    fn servers(self) -> &'static [&'static str] {
        match self {
            Flavour::Mysql => &["mysqld"],
            Flavour::Mariadb => &["mariadbd", "mysqld"],
        }
    }

    fn clients(self) -> &'static [&'static str] {
        match self {
            Flavour::Mysql => &["mysql"],
            Flavour::Mariadb => &["mariadb", "mysql"],
        }
    }

    /// The first version that Spul runs.
    fn oldest(self) -> (u32, u32) {
        match self {
            Flavour::Mysql => (8, 0),
            Flavour::Mariadb => (10, 11),
        }
    }

    /// Why it does not run the server that says it is `version`, if it does
    /// not. Many systems call MariaDB's `mysqld` too.
    fn refuses(self, version: &str) -> Option<String> {
        let is = if version.contains("MariaDB") {
            Flavour::Mariadb
        } else {
            Flavour::Mysql
        };
        if is != self {
            return Some(format!("is {}", is.called()));
        }
        let number = version.split_once("Ver ").map_or("", |(_, rest)| rest);
        let mut parts = number.split(|c: char| !c.is_ascii_digit());
        let mut part = || parts.next().and_then(|n| n.parse::<u32>().ok());
        let (oldest, found) = (self.oldest(), (part(), part()));
        match found {
            (Some(major), Some(minor)) if (major, minor) >= oldest => None,
            _ => Some(format!(
                "is not {} {}.{} or later: {}",
                self.called(),
                oldest.0,
                oldest.1,
                version.trim()
            )),
        }
    }
}

/// The first of `names` that is a program in one of `dirs`.
fn program(dirs: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    let mut paths = dirs.iter().flat_map(|dir| {
        names
            .iter()
            .map(move |n| dir.join(format!("{n}{EXE_SUFFIX}")))
    });
    paths.find(|path| path.is_file())
}

impl Programs {
    pub(super) async fn find(flavour: Flavour) -> ToolResult<Programs> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path: Vec<PathBuf> = std::env::split_paths(&path).collect();
        let given = std::env::var_os(flavour.variable()).filter(|v| !v.is_empty());
        let dirs = match &given {
            Some(dir) => vec![PathBuf::from(dir)],
            None => path.iter().cloned().chain(system::installed()).collect(),
        };
        let mut why = Vec::new();
        for dir in dirs {
            let Some(server) = program(std::slice::from_ref(&dir), flavour.servers()) else {
                continue;
            };
            let mut version = Command::new(&server);
            version.args(["--no-defaults", "--version"]);
            let version = version.stdin(Stdio::null()).output().await;
            let refused = match version {
                Err(e) => Some(format!("does not start: {e}")),
                Ok(out) if !out.status.success() => {
                    let said = String::from_utf8_lossy(&out.stderr);
                    Some(format!("does not run: {} {}", out.status, said.trim()))
                }
                Ok(out) => flavour.refuses(&String::from_utf8_lossy(&out.stdout)),
            };
            if let Some(refused) = refused {
                why.push(format!("{} {refused}", server.display()));
                continue;
            }
            // Its own files are beside it, and not beside a link to it.
            let server = system::real(&server)
                .map_err(|e| internal(format!("cannot find {}: {e}", server.display())))?;
            // Debian has the server in `sbin` and the rest in `bin`.
            let mut near = vec![dir.clone()];
            near.extend(dir.parent().map(|up| up.join("bin")));
            near.extend(server.parent().map(Path::to_path_buf));
            near.extend(path.iter().cloned());
            let Some(client) = program(&near, flavour.clients()) else {
                why.push(format!("{} has no client beside it", server.display()));
                continue;
            };
            return Ok(Programs {
                flavour,
                server,
                client,
            });
        }
        why.sort();
        why.dedup();
        let why = why.iter().map(|w| format!("\n{w}")).collect::<String>();
        Err(internal(format!(
            "no {called} found for the slice's databases: install {called} {}.{} or later, or set \
             {} to the directory of its programs{why}",
            flavour.oldest().0,
            flavour.oldest().1,
            flavour.variable(),
            called = flavour.called(),
        )))
    }

    /// The directory all of it is installed in.
    fn base(&self) -> &Path {
        let dir = self.server.parent().unwrap_or(&self.server);
        dir.parent().unwrap_or(dir)
    }

    /// The server, with no options yet but where it is.
    pub(super) fn server(&self) -> Command {
        let mut server = Command::new(&self.server);
        server
            .arg("--no-defaults")
            .arg(option("basedir", self.base()));
        server
    }

    /// What makes the data of a server that has none, in `data`. What it
    /// needs meanwhile goes in `scratch`: a MariaDB that starts deletes the
    /// temporary tables it finds, also those of another that is starting.
    pub(super) fn initialize(&self, data: &Path, scratch: &Path) -> ToolResult<Command> {
        let script = ["mariadb-install-db", "mysql_install_db"];
        let near = ["bin", "scripts"].map(|dir| self.base().join(dir));
        let mut command = match self.flavour {
            Flavour::Mariadb => {
                let script = program(&near, &script).ok_or_else(|| {
                    let base = self.base().display();
                    internal(format!("MariaDB in {base} has no mariadb-install-db"))
                })?;
                let mut install = Command::new(script);
                system::install(&mut install, self.base(), scratch);
                install
            }
            Flavour::Mysql => {
                let mut server = self.server();
                server
                    .args(["--initialize-insecure", "--innodb-doublewrite=OFF"])
                    .args(["--innodb-flush-log-at-trx-commit=0", "--skip-log-bin"])
                    // MySQL has had the second since 8.0.30.
                    .args([
                        "--auto-generate-certs=OFF",
                        "--loose-innodb-redo-log-capacity=64M",
                    ])
                    .args(system::options(self.flavour))
                    .arg(option("tmpdir", scratch));
                server
            }
        };
        command.arg(option("datadir", data));
        Ok(command)
    }

    /// The client, connected to `database` on `port`, or to none if that is
    /// empty. It answers with one row to a line.
    pub(super) fn client(&self, port: u16, database: &str) -> Command {
        let mut client = Command::new(&self.client);
        client
            .args(["--no-defaults", "--protocol=tcp", "--host=127.0.0.1"])
            .args([&format!("--port={port}"), &format!("--user={USER}")])
            .args(["--default-character-set=utf8mb4", "--batch"])
            .args(["--raw", "--skip-column-names"])
            // The user has none, whatever this machine keeps for another.
            .arg("--skip-password")
            .env_remove("MYSQL_PWD")
            .arg(match self.flavour {
                Flavour::Mysql => "--ssl-mode=DISABLED",
                Flavour::Mariadb => "--skip-ssl",
            });
        if !database.is_empty() {
            client.arg(format!("--database={database}"));
        }
        client
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_for_another_server_is_not_sent() {
        let programs = Programs {
            flavour: Flavour::Mysql,
            server: "mysqld".into(),
            client: "mysql".into(),
        };
        let client = programs.client(1, "");
        let mut vars = client.as_std().get_envs();
        assert!(vars.any(|var| var == ("MYSQL_PWD".as_ref(), None)));
    }

    #[test]
    fn only_a_server_of_its_own_kind_and_new_enough_is_run() {
        let mysql = "/usr/sbin/mysqld  Ver 8.0.46-0ubuntu0.24.04.5 for Linux on x86_64 ((Ubuntu))";
        let mariadb = "mysqld  Ver 10.11.14-MariaDB-0ubuntu0.24.04.1 for debian-linux-gnu";
        assert_eq!(Flavour::Mysql.refuses(mysql), None);
        assert_eq!(Flavour::Mariadb.refuses(mariadb), None);
        assert_eq!(Flavour::Mysql.refuses(mariadb).unwrap(), "is MariaDB");
        assert_eq!(Flavour::Mariadb.refuses(mysql).unwrap(), "is MySQL");
        let new = "mysqld  Ver 26.10.0 for Linux on x86_64 (MySQL Community Server - GPL)";
        assert_eq!(Flavour::Mysql.refuses(new), None);
        let old = "mysqld  Ver 5.7.44 for Linux on x86_64 (MySQL Community Server (GPL))";
        assert!(Flavour::Mysql
            .refuses(old)
            .unwrap()
            .contains("8.0 or later"));
        let old = "mariadbd  Ver 10.6.18-MariaDB for debian-linux-gnu on x86_64";
        let old = Flavour::Mariadb.refuses(old).unwrap();
        assert!(old.contains("10.11 or later"), "{old}");
        assert!(Flavour::Mysql.refuses("").is_some());
    }
}

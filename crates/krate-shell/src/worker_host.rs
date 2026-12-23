//! Runs workers as child processes. Each has the SDK on an address of its
//! own, where it can call what its declaration permits.

use std::sync::Arc;

use krate_native_platform::Handler;
use krate_native_proto::error::HostResult;
use krate_native_proto::manifest::Manifest;
use krate_native_proto::permission::PermissionSet;
use krate_native_proto::wire::Payload;

use crate::child::{Child, Exit, SdkSocket, Start, sdk_socket};
use crate::hosts::{Hosts, JS_READY, command};
use crate::registry::Ctx;
use crate::scheme::{self, Server};
use crate::sdk::worker::{MESSAGE, Order, Process, Runner};

pub struct WorkerHost {
    pub hosts: Arc<Hosts>,
    pub manifest: Manifest,
}

pub struct WorkerProcess {
    child: Arc<Child>,
    pid: u32,
    /// Closed with the process.
    _sdk: SdkSocket,
    _scope: Scoped,
}

/// What a worker may call, until it is gone.
struct Scoped {
    permissions: PermissionSet,
    owner: String,
}

impl Drop for Scoped {
    fn drop(&mut self) {
        self.permissions.unscope(&self.owner);
    }
}

/// How a script starts when its declaration does not say.
fn default_command(runtime: &str, given: &[String]) -> Result<Vec<String>, String> {
    let words: &[&str] = match runtime {
        _ if !given.is_empty() => return Ok(given.to_vec()),
        "node" => &["node", "{entry}"],
        "bun" => &["bun", "run", "{entry}"],
        "deno" => {
            return Err("the deno runtime needs a command in the worker declaration".into());
        }
        _ => &[],
    };
    Ok(words.iter().map(|w| (*w).to_owned()).collect())
}

impl Runner for WorkerHost {
    type Process = WorkerProcess;

    async fn start(&self, order: &Order) -> Result<WorkerProcess, String> {
        let (hosts, spec) = (&self.hosts, &order.spec);
        let given = default_command(&spec.runtime, &spec.command)?;
        let (program, mut args) = command(hosts.files.dir(), &spec.runtime, &spec.entry, &given)?;
        args.extend(spec.args.iter().chain(&order.args).map(Into::into));

        let owner = order.owner();
        let permissions = hosts.registry.permissions().clone();
        permissions
            .scope(&owner, &spec.permissions)
            .map_err(|e| e.to_string())?;
        let scope = Scoped {
            permissions,
            owner: owner.clone(),
        };
        let mut options = scheme::Options::new(hosts.registry.clone());
        options.dev = hosts.dev;
        let caller: Arc<str> = owner.into();
        options.identify = Some(Box::new(move |_| Some(caller.clone())));
        let handler: Arc<dyn Handler> = Server::new(options);
        let dir = hosts.sockets().await?;
        let sdk = sdk_socket(&dir, handler)
            .await
            .map_err(|e| format!("opening the private SDK address: {e}"))?;

        let mut env = hosts.env(&self.manifest, sdk.endpoint.to_string());
        for (name, value) in [
            ("KRATE_WORKER_ID", order.id.as_str()),
            ("KRATE_WORKER_NAME", &spec.name),
            ("NODE_ENV", hosts.node_env()),
        ] {
            env.push((name.into(), value.into()));
        }
        env.extend(order.env.iter().map(|(k, v)| (k.clone(), v.into())));
        let start = Start {
            program,
            args,
            dir: Some(hosts.files.dir().to_owned()),
            env,
        };
        let script = ["node", "bun", "deno"].contains(&spec.runtime.as_str());
        let child = Hosts::child(&format!("worker {}", spec.name), script, JS_READY, dir);
        child.start(&start).await?;
        Ok(WorkerProcess {
            pid: child.pid().await.unwrap_or(0),
            child,
            _sdk: sdk,
            _scope: scope,
        })
    }
}

impl Process for WorkerProcess {
    fn pid(&self) -> u32 {
        self.pid
    }

    async fn post(&self, args: Payload) -> HostResult<()> {
        let remote = self.child.remote();
        remote.call(MESSAGE, &Ctx::default(), args).await.map(drop)
    }

    async fn exited(&self) -> Exit {
        let exit = self.child.exited().await;
        // Takes its socket away.
        self.child.stop().await;
        exit.unwrap_or(Exit { code: -1 })
    }

    async fn stop(&self) {
        self.child.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_have_a_command() {
        let given = |c: &[&str]| c.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            default_command("node", &[]),
            Ok(given(&["node", "{entry}"]))
        );
        let own = given(&["deno", "run", "{entry}"]);
        assert_eq!(default_command("deno", &own), Ok(own));
        assert!(default_command("deno", &[]).is_err());
        assert_eq!(default_command("exec", &[]), Ok(Vec::new()));
    }
}

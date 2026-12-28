//! Sesiones SSH que quedan abiertas en el servidor (tmux): saber si hay algo corriendo antes de
//! cerrar una consola y encontrar, al volver a conectarse, las que dejó abiertas este usuario.
//!
//! Cada usuario de Linux tiene su propio tmux (el socket es por uid), así que nunca se ven las
//! de otra cuenta del servidor. Si varios técnicos entran con la misma cuenta (root), cada
//! sesión lleva la marca del usuario de AgentDesk que la abrió y solo se le ofrece a él.

use std::collections::{HashMap, HashSet};

/// Variable de la sesión de tmux con el usuario de AgentDesk que la abrió.
pub const OWNER_VAR: &str = "AGENTDESK_OWNER";
const PREFIX: &str = "agentdesk-";
const PS_MARK: &str = "==AGENTDESK-PS";
const END_MARK: &str = "==AGENTDESK-FIN";

/// De quién es la sesión y si al conectar se vuelve a las que dejó abiertas.
#[derive(Clone, Default)]
pub struct Persist {
    /// Usuario de AgentDesk (su id). Vacío = sin marca, y entonces no se buscan sesiones.
    pub owner: String,
    /// Primera conexión de una pestaña nueva: buscar las sesiones que quedaron abiertas.
    pub adopt: bool,
}

/// Solo letras, números y guiones: va dentro de un comando.
pub fn safe_owner(owner: &str) -> String {
    owner.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect()
}

/// Lista las sesiones de `owner` que nadie está mirando, de la más vieja a la más nueva.
pub fn list_cmd(owner: &str) -> String {
    let o = safe_owner(owner);
    format!(
        "exec sh -c 'T=\"tmux -L agentdesk\"; \
for s in $($T list-sessions -F \"#{{session_created}}:#{{session_attached}}:#{{session_name}}\" 2>/dev/null | sort -n); do \
r=${{s#*:}}; case $r in 0:{PREFIX}*) n=${{r#0:}}; \
if [ \"$($T show-environment -t $n {OWNER_VAR} 2>/dev/null)\" = \"{OWNER_VAR}={o}\" ]; then echo $n; fi;; esac; done; true'"
    )
}

/// Claves de las sesiones que devolvió [`list_cmd`].
pub fn parse_list(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix(PREFIX))
        .filter(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric()))
        .map(str::to_string)
        .collect()
}

/// Pide los procesos de cada sesión (`sessions` son nombres de tmux) y la lista de procesos.
pub fn probe_cmd(sessions: &[String]) -> String {
    format!(
        "exec sh -c 'for n in {}; do \
tmux -L agentdesk list-panes -s -t $n -F \"P $n #{{pane_pid}} #{{pane_current_command}}\" 2>/dev/null; done; \
echo {PS_MARK}; (ps -e -o pid= -o ppid= -o args= 2>/dev/null || ps -o pid,ppid,args 2>/dev/null) | cut -c1-400; echo {END_MARK}'",
        sessions.join(" ")
    )
}

/// Lo que está corriendo en cada sesión: nombre de tmux → programas (vacío = solo el shell
/// esperando). Una sesión que no está en el mapa ya no existe (o el servidor no tiene tmux).
pub type Running = HashMap<String, Vec<String>>;

/// Interpreta la salida de [`probe_cmd`]. `None` si vino cortada.
pub fn parse_probe(out: &str) -> Option<Running> {
    let (panes, rest) = out.split_once(PS_MARK)?;
    let (ps, _) = rest.rsplit_once(END_MARK)?;
    let mut args: HashMap<u32, &str> = HashMap::new();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for l in ps.lines() {
        let Some((pid, l)) = l.trim_start().split_once(char::is_whitespace) else { continue };
        let Some((ppid, cmd)) = l.trim_start().split_once(char::is_whitespace) else { continue };
        let (Ok(pid), Ok(ppid)) = (pid.parse::<u32>(), ppid.parse::<u32>()) else { continue };
        args.insert(pid, cmd.trim());
        children.entry(ppid).or_default().push(pid);
    }
    let mut res = Running::new();
    for l in panes.lines() {
        let mut it = l.trim().splitn(4, ' ');
        let (Some("P"), Some(name), Some(pid)) = (it.next(), it.next(), it.next()) else { continue };
        let Ok(pid) = pid.parse::<u32>() else { continue };
        let found = res.entry(name.to_string()).or_default();
        if args.contains_key(&pid) {
            collect(pid, &args, &children, &mut HashSet::new(), found);
        } else if let Some(cmd) = it.next().map(str::trim).filter(|c| !c.is_empty()) {
            // Sin lista de procesos: alcanza con el programa que está en primer plano.
            if kind(cmd) == Kind::Busy {
                found.push(label(cmd));
            }
        }
    }
    Some(res)
}

#[derive(PartialEq, Debug)]
enum Kind {
    /// Shell esperando órdenes, o `su`/`sudo` que abrió uno: cuenta lo que tenga adentro.
    Idle,
    /// Auxiliar del prompt o proceso ya terminado.
    Ignore,
    Busy,
}

fn kind(cmd: &str) -> Kind {
    let mut words = cmd.split_whitespace();
    let Some(first) = words.next() else { return Kind::Ignore };
    if cmd.contains("<defunct>") {
        return Kind::Ignore;
    }
    match program(first) {
        // Con un script o `-c algo` el shell está trabajando; pelado, espera órdenes.
        "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "ash" | "csh" | "tcsh" => {
            if words.all(|w| w.starts_with('-')) {
                Kind::Idle
            } else {
                Kind::Busy
            }
        }
        "su" | "sudo" | "doas" | "login" => Kind::Idle,
        "ssh-agent" | "gpg-agent" => Kind::Ignore,
        p if p.starts_with("gitstatusd") => Kind::Ignore,
        _ => Kind::Busy,
    }
}

/// `/usr/bin/vim` → `vim`; `-bash` (shell de login) → `bash`.
fn program(arg0: &str) -> &str {
    let p = arg0.rsplit('/').next().unwrap_or(arg0);
    p.trim_start_matches('-').trim_end_matches(':')
}

/// Nombre corto para mostrar: el programa y el comienzo de sus argumentos.
fn label(cmd: &str) -> String {
    const MAX: usize = 48;
    let (first, rest) = cmd.split_once(char::is_whitespace).unwrap_or((cmd, ""));
    let s = format!("{} {}", program(first), rest.trim());
    let s: String = s.trim().chars().filter(|c| !c.is_control()).collect();
    if s.chars().count() > MAX {
        format!("{}…", s.chars().take(MAX - 1).collect::<String>().trim_end())
    } else {
        s
    }
}

fn collect(pid: u32, args: &HashMap<u32, &str>, children: &HashMap<u32, Vec<u32>>, seen: &mut HashSet<u32>, out: &mut Vec<String>) {
    if !seen.insert(pid) {
        return;
    }
    let Some(cmd) = args.get(&pid) else { return };
    match kind(cmd) {
        Kind::Ignore => {}
        Kind::Busy => {
            let l = label(cmd);
            if !out.contains(&l) {
                out.push(l);
            }
        }
        Kind::Idle => {
            for c in children.get(&pid).into_iter().flatten() {
                collect(*c, args, children, seen, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(ps: &str) -> Vec<String> {
        let out = format!("P agentdesk-a 10 bash\n{PS_MARK}\n{ps}\n{END_MARK}\n");
        parse_probe(&out).unwrap().remove("agentdesk-a").unwrap()
    }

    #[::core::prelude::v1::test]
    fn idle_shells_are_not_running() {
        assert!(probe("  10  1 -bash").is_empty());
        // root por sudo o su, sin nada más.
        assert!(probe("10 1 -bash\n11 10 sudo -i\n12 11 -bash").is_empty());
        assert!(probe("10 1 -bash\n11 10 su - root\n12 11 -bash").is_empty());
        // Auxiliar del prompt de zsh y un proceso ya terminado.
        assert!(probe("10 1 -zsh\n11 10 /home/j/.cache/gitstatus/gitstatusd-linux-x86_64 -G v1\n12 10 [make] <defunct>").is_empty());
    }

    #[::core::prelude::v1::test]
    fn programs_scripts_and_background_jobs_are_running() {
        assert_eq!(probe("10 1 -bash\n11 10 /usr/bin/vim notas.txt"), ["vim notas.txt"]);
        assert_eq!(probe("10 1 -bash\n11 10 bash deploy.sh\n12 11 sleep 5"), ["bash deploy.sh"]);
        assert_eq!(probe("10 1 -bash\n11 10 sudo apt upgrade\n12 11 apt upgrade"), ["apt upgrade"]);
        assert_eq!(probe("10 1 -bash\n11 10 make -j4\n12 10 htop"), ["make -j4", "htop"]);
        // `exec programa` reemplaza al shell.
        assert_eq!(probe("10 1 python3 train.py"), ["python3 train.py"]);
        // Lo de otra sesión no cuenta.
        assert!(probe("10 1 -bash\n20 1 -bash\n21 20 vim").is_empty());
    }

    #[::core::prelude::v1::test]
    fn falls_back_to_the_foreground_program_without_ps() {
        let out = format!("P agentdesk-a 10 bash\nP agentdesk-b 11 top\n{PS_MARK}\n{END_MARK}\n");
        let r = parse_probe(&out).unwrap();
        assert!(r["agentdesk-a"].is_empty());
        assert_eq!(r["agentdesk-b"], ["top"]);
    }

    #[::core::prelude::v1::test]
    fn truncated_probe_is_unknown_and_missing_sessions_are_absent() {
        assert!(parse_probe("P agentdesk-a 10 bash\n").is_none());
        assert!(parse_probe(&format!("{PS_MARK}\n10 1 -bash\n")).is_none());
        assert!(parse_probe(&format!("{PS_MARK}\n10 1 -bash\n{END_MARK}\n")).unwrap().is_empty());
    }

    #[::core::prelude::v1::test]
    fn list_keeps_only_agentdesk_sessions_and_owner_is_sanitized() {
        assert_eq!(parse_list("Bienvenido\nagentdesk-abc123\nagentdesk-\nagentdesk-a;b\nagentdesk-def\n"), ["abc123", "def"]);
        assert_eq!(safe_owner("a-1'; rm -rf /"), "a-1rm-rf");
    }

    #[::core::prelude::v1::test]
    fn long_labels_are_cut() {
        let l = label(&format!("/usr/bin/node {}", "x".repeat(200)));
        assert_eq!(l.chars().count(), 48);
        assert!(l.starts_with("node x") && l.ends_with('…'));
    }
}

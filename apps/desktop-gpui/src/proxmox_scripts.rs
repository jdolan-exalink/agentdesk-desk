//! Actualizar nodos de Proxmox desde AgentDesk.
//!
//! El trabajo corre en el nodo como unidad de systemd (`systemd-run`), no colgado de la
//! sesión SSH: si se corta la conexión o se cierra la pestaña, la actualización sigue y
//! no queda `dpkg` a medias. La pestaña solo muestra el registro en vivo.
//! El guion viaja en base64 para no pelear con comillas a través de sudo y de los saltos
//! SSH entre nodos.

use crate::proxmox::{on_node, safe_name, PveInventory};
use base64::Engine;

const LOG_NODE: &str = "/var/log/agentdesk-pve-update.log";
const LOG_CLUSTER: &str = "/var/log/agentdesk-pve-rolling.log";

/// Actualización de un nodo: revisión previa, `apt dist-upgrade` y aviso de reinicio.
pub const NODE_UPDATE: &str = r##"#!/bin/sh
export DEBIAN_FRONTEND=noninteractive
echo "== Revisión previa en $(hostname) =="
if command -v pvecm >/dev/null 2>&1 && pvecm status >/dev/null 2>&1; then
  if pvecm status | grep -Eq 'Quorate:[[:space:]]+Yes'; then echo "Quórum del cluster: bien"; else echo "El cluster NO tiene quórum: no actualizo."; exit 1; fi
fi
root_mb=$(df -Pm / | awk 'NR==2{print $4}')
boot_mb=$(df -Pm /boot 2>/dev/null | awk 'NR==2{print $4}')
echo "Espacio libre: / ${root_mb} MB, /boot ${boot_mb:-?} MB"
if [ "${root_mb:-0}" -lt 1024 ]; then echo "Queda poco espacio en / (menos de 1 GB): liberá espacio antes."; exit 1; fi
if [ -n "$boot_mb" ] && [ "$boot_mb" -lt 100 ]; then echo "Queda poco espacio en /boot: borrá kernels viejos (proxmox-boot-tool clean / apt autoremove)."; exit 1; fi
if ! apt-get update; then echo "apt update falló: revisá los repositorios (Actualizaciones › Repositorios en el panel web)."; exit 1; fi
n=$(apt-get -s dist-upgrade 2>/dev/null | grep -c '^Inst ')
if [ "$n" -eq 0 ]; then echo "== El nodo ya está al día =="; exit 0; fi
echo "== $n paquetes para actualizar =="
apt-get -s dist-upgrade 2>/dev/null | awk '/^Inst /{print "  " $2}'
echo "== Actualizando (apt dist-upgrade) =="
apt-get -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold dist-upgrade
rc=$?
if [ $rc -ne 0 ]; then echo "== La actualización falló (código $rc) =="; exit $rc; fi
run=$(uname -r)
new=$(ls /boot/vmlinuz-* 2>/dev/null | sed 's|/boot/vmlinuz-||' | sort -V | tail -n1)
echo "== Listo =="
if [ -n "$new" ] && [ "$run" != "$new" ]; then echo "Hay un kernel nuevo ($new): reiniciá el nodo cuando puedas (clic derecho en el nodo › Reiniciar)."; fi
"##;

/// Actualización del cluster de a un nodo. Se completan `@@NODES@@` («nombre:ip» por
/// línea, el nodo donde corre al final) y `@@SELF@@`.
pub const CLUSTER_UPDATE: &str = r###"#!/bin/sh
SELF="@@SELF@@"
NODES="@@NODES@@"
STEP="@@STEP@@"
on() { # on NODO IP comando…
  n="$1"; ip="$2"; shift 2
  if [ "$n" = "$SELF" ]; then sh -c "$*"; else ssh -T -o BatchMode=yes -o ConnectTimeout=10 -o StrictHostKeyChecking=accept-new -o LogLevel=ERROR "root@$ip" "$*"; fi
}
quorate() { pvecm status 2>/dev/null | grep -Eq 'Quorate:[[:space:]]+Yes'; }
online() { pvesh get /nodes/$1/status --output-format json >/dev/null 2>&1; }
other_node() { # primer nodo distinto de $1 que responda
  for l in $NODES; do o=${l%%:*}; [ "$o" != "$1" ] && online "$o" && { echo "$o"; return; }; done
}
echo "== Actualización del cluster, de a un nodo ($(date '+%d/%m %H:%M')) =="
for l in $NODES; do
  n=${l%%:*}; ip=${l#*:}
  echo; echo "======== Nodo $n ========"
  if ! quorate; then echo "El cluster no tiene quórum: me detengo."; exit 1; fi
  if ! online "$n"; then echo "El nodo $n no responde: me detengo."; exit 1; fi
  ha-manager crm-command node-maintenance enable "$n" >/dev/null 2>&1 && echo "Modo mantenimiento de HA en $n (sus VMs con HA se mudan solas)"
  dest=$(other_node "$n")
  moved=""
  if [ -n "$dest" ]; then
    for id in $(on "$n" "$ip" "qm list 2>/dev/null | awk 'NR>1 && \$3==\"running\"{print \$1}'"); do
      ha-manager status 2>/dev/null | grep -q "vm:$id " && continue
      echo "Migrando VM $id a $dest…"
      if on "$n" "$ip" "qm migrate $id $dest --online --with-local-disks" >/dev/null 2>&1; then moved="$moved vm:$id"; echo "  VM $id en $dest"; else echo "  VM $id no se pudo migrar: se apaga y vuelve a encender con el reinicio"; fi
    done
    for id in $(on "$n" "$ip" "pct list 2>/dev/null | awk 'NR>1 && \$2==\"running\"{print \$1}'"); do
      ha-manager status 2>/dev/null | grep -q "ct:$id " && continue
      echo "Migrando contenedor $id a $dest (con reinicio)…"
      if on "$n" "$ip" "pct migrate $id $dest --restart" >/dev/null 2>&1; then moved="$moved ct:$id"; echo "  Contenedor $id en $dest"; else echo "  Contenedor $id no se pudo migrar"; fi
    done
  fi
  echo "Actualizando $n…"
  if ! on "$n" "$ip" "echo $STEP | base64 -d > /root/agentdesk-pve-update.sh && sh /root/agentdesk-pve-update.sh"; then
    echo "La actualización de $n falló: me detengo (los invitados que se movieron quedan en $dest)."; exit 1
  fi
  need=$(on "$n" "$ip" "r=\$(uname -r); k=\$(ls /boot/vmlinuz-* 2>/dev/null | sed 's|/boot/vmlinuz-||' | sort -V | tail -n1); [ -n \"\$k\" ] && [ \"\$r\" != \"\$k\" ] && echo si")
  if [ "$n" = "$SELF" ]; then
    ha-manager crm-command node-maintenance disable "$n" >/dev/null 2>&1
    if [ "$need" = si ]; then
      echo "Este nodo ($n) se reinicia en 1 minuto para cargar el kernel nuevo. Los invitados que se movieron quedan en $dest:$moved"
      echo "== Cluster actualizado =="
      shutdown -r +1 "AgentDesk: reinicio por actualización de Proxmox" >/dev/null 2>&1
    else
      dip=$(echo "$NODES" | tr ' ' '\n' | grep "^$dest:" | cut -d: -f2)
      for m in $moved; do
        id=${m#*:}; echo "Devolviendo $m a $n…"
        if [ "${m%%:*}" = vm ]; then on "$dest" "$dip" "qm migrate $id $n --online --with-local-disks" >/dev/null 2>&1; else on "$dest" "$dip" "pct migrate $id $n --restart" >/dev/null 2>&1; fi
      done
      echo "== Cluster actualizado =="
    fi
    exit 0
  fi
  if [ "$need" = si ]; then
    echo "Reiniciando $n…"
    on "$n" "$ip" "shutdown -r now" >/dev/null 2>&1
    sleep 60
    i=0; until online "$n" && quorate; do i=$((i+1)); [ $i -gt 90 ] && { echo "$n no volvió en 15 minutos: me detengo."; exit 1; }; sleep 10; done
    echo "$n volvió y el cluster tiene quórum"
  fi
  ha-manager crm-command node-maintenance disable "$n" >/dev/null 2>&1
  dip=$(echo "$NODES" | tr ' ' '\n' | grep "^$dest:" | cut -d: -f2)
  for m in $moved; do
    id=${m#*:}; echo "Devolviendo $m a $n…"
    if [ "${m%%:*}" = vm ]; then on "$dest" "$dip" "qm migrate $id $n --online --with-local-disks" >/dev/null 2>&1; else on "$dest" "$dip" "pct migrate $id $n --restart" >/dev/null 2>&1; fi
  done
done
echo "== Cluster actualizado =="
"###;

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s.as_bytes())
}

/// Lanza `script` como unidad de systemd en el nodo y sigue su registro hasta que termina.
fn detached(unit: &str, log: &str, script: &str) -> String {
    format!(
        "sh -c 'echo {} | base64 -d > /root/{unit}.sh && : > {log} && \
systemd-run --unit={unit}-$(date +%s) --collect --quiet sh -c \"sh /root/{unit}.sh >> {log} 2>&1; echo AGENTDESK_FIN \\$? >> {log}\" && \
( tail -n +1 -f {log} & echo $! > /tmp/{unit}.tail ) | sed -u \"/^AGENTDESK_FIN/q\"; kill $(cat /tmp/{unit}.tail) 2>/dev/null; \
echo; echo Podés cerrar esta pestaña.; sleep 3600'",
        b64(script)
    )
}

/// Comando de la pestaña «Actualizar nodo».
pub fn node_update_cmd(inv: &PveInventory, user: &str, node: &str) -> Option<String> {
    on_node(inv, user, node, &detached("agentdesk-pve-update", LOG_NODE, NODE_UPDATE), true)
}

/// Comando de la pestaña «Actualizar el cluster de a un nodo» (corre en el nodo de entrada).
pub fn cluster_update_cmd(inv: &PveInventory, user: &str) -> Option<String> {
    let me = inv.local_node.clone();
    if !safe_name(&me) || inv.nodes.len() < 2 {
        return None;
    }
    let mut order: Vec<String> = Vec::new();
    for n in inv.nodes.iter().filter(|n| n.name != me) {
        let ip = n.ip.clone().filter(|ip| ip.chars().all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':')))?;
        if !safe_name(&n.name) || !n.online {
            return None;
        }
        order.push(format!("{}:{ip}", n.name));
    }
    order.push(format!("{me}:127.0.0.1"));
    let script = CLUSTER_UPDATE.replace("@@SELF@@", &me).replace("@@NODES@@", &order.join(" ")).replace("@@STEP@@", &b64(NODE_UPDATE));
    on_node(inv, user, &me, &detached("agentdesk-pve-rolling", LOG_CLUSTER, &script), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxmox::PveNode;

    fn inv() -> PveInventory {
        PveInventory {
            cluster: "casa".into(),
            local_node: "pve1".into(),
            nodes: vec![
                PveNode { name: "pve1".into(), online: true, ip: Some("10.0.0.1".into()), cpu: 0., mem: 0, maxmem: 0 },
                PveNode { name: "pve2".into(), online: true, ip: Some("10.0.0.2".into()), cpu: 0., mem: 0, maxmem: 0 },
            ],
            guests: vec![],
        }
    }

    #[test]
    fn scripts_are_base64_and_hop() {
        let c = node_update_cmd(&inv(), "root", "pve2").unwrap();
        assert!(c.starts_with("ssh -t "));
        assert!(c.contains("root@10.0.0.2"));
        let c = cluster_update_cmd(&inv(), "root").unwrap();
        assert!(c.starts_with("sh -c 'echo "));
        let b = c.split_whitespace().nth(3).unwrap();
        let raw = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(b).unwrap()).unwrap();
        assert!(raw.contains("NODES=\"pve2:10.0.0.2 pve1:127.0.0.1\""));
        let mut one = inv();
        one.nodes.truncate(1);
        assert!(cluster_update_cmd(&one, "root").is_none());
    }
}


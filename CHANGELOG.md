# Cambios de AgentDesk

Cada sección `## X.Y.Z — fecha` con viñetas `- ...` es lo que el cliente muestra
al ofrecer una actualización (lo firma `agentdesk-release-sign`). Escribí las
viñetas pensando en el técnico que las va a leer, no en el código.

## 0.4.34 — 2027-01-02

- Proxmox: la lista muestra la IP de cada VM y contenedor encendido, al lado del nombre. Con varias IPs se ve la primera y «+N»; al pasar el mouse aparecen todas y un clic la copia.
- Proxmox: las VMs y contenedores que abrís ahora aparecen en Recientes (Inicio y la lista). Un clic los vuelve a abrir; en los contenedores también está el botón de Archivos.
- Proxmox: se quitó «Consola serie (qm terminal)» del menú de las VMs, porque no funcionaba. Para entrar a una VM usá la consola (pantalla), o SSH/RDP a su IP.
- Misma versión para todo: escritorio (Windows, Mac y Linux), celular, web y servidor vuelven a tener el mismo número.

## 0.4.33 — 2027-01-01

- Web: la lista de Dispositivos ocupa toda la ventana, sin el recuadro ni los márgenes, en la compu, el iPad y el celular. Al desplazar se mueve solo la lista.
- Web: «Configuración general», en el menú de tu cuenta, con un botón para instalar AgentDesk en el dispositivo que estás usando. Si el navegador no deja instalar con un botón (iPad, iPhone, Safari, Firefox), muestra los pasos.
- Web en el celular: la barra de arriba ya no queda cortada, y en Inicio se vuelven a ver los contadores y Recientes.
- Web: Soporte, IA y automatización e Informes ahora son páginas de la app, a pantalla completa en la compu, el iPad y el celular.
- Web › Soporte: tickets con su ficha (reclamar, prioridad, asignar, comentar, cargar tiempo, escalar y resolver), historial de sesiones y base de conocimiento.
- Web › IA y automatización (nueva): asistente con planes para aprobar, resumen del día, tareas para ejecutar o programar, políticas, ejecuciones con el resultado de cada equipo y alertas. Crear y firmar tareas sigue en la app de escritorio, donde está tu clave.
- Web › Informes: cada equipo con su salud en vivo, las últimas 24 h, alertas y actividad; informe de tickets con PDF y CSV; y uso de los últimos 7, 30 o 90 días.

## 0.4.32 — 2026-12-30

- Formularios para agregar rediseñados, todos iguales: equipo, servidor Linux, SSH, RDP, Proxmox y contacto. Cada campo tiene su nombre siempre a la vista, y Cancelar, «Agregar y conectar» y Agregar quedan abajo. También en la consola web, en la compu y en el celular.
- Al escribir el ID se ve qué equipo es (nombre, sistema y si está en línea) antes de agregarlo. Si no existe o ya lo tenés guardado, te lo dice ahí mismo. Requiere el servidor actualizado; con uno anterior se agrega igual, sin esa vista previa.
- Grupo: la lista tiene buscador, muestra cuántos equipos hay en cada uno y permite crear un grupo nuevo sin salir del formulario. Se abre por encima, sin cambiar el tamaño. También en SSH y RDP directos, donde antes no se podía elegir.
- «Agregar y conectar» agrega el equipo y abre la conexión de una vez. Enter agrega y Esc cierra.
- Se quitó la lista para mover equipos existentes: se hace arrastrándolos en la libreta.
- Eliminar una conexión SSH o RDP desde su formulario ahora pide confirmación.
- «Asignar equipo por ID o email» no mostraba el formulario en la vista de árbol; ahora sí.

## 0.4.31 — 2026-12-30

- Agregar equipo: ahora podés poner la contraseña en el mismo formulario y queda guardada en tu cuenta, así la primera conexión ya no la pide. Está al agregar un equipo por ID, al asignarlo por ID o email, al agregar un servidor Linux y en la consola web.
- Si el equipo solo tiene la contraseña aleatoria, escribila y AgentDesk le pone una fija. En «Este equipo», la que escribas pasa a ser su contraseña fija.
- Si la contraseña no es la correcta, el equipo se agrega igual y AgentDesk te la vuelve a pedir ahí mismo.
- Agregar equipo: el grupo donde queda se elige de una lista. En la consola web no se podía elegir, y en la app había que ir pasando de a uno.
- Web: «Editar» un equipo también permite cargar su contraseña.

## 0.4.30 — 2026-12-29

- Terminal SSH: la rueda del mouse ahora sube y baja la conversación en opencode, y funciona en los demás programas que usan el mouse (htop, por ejemplo). Antes AgentDesk movía su propio historial y el programa no se enteraba. Con Shift + rueda se sigue viendo el historial de la consola.
- Eliminar un grupo, un contacto o una conexión reciente ahora pide confirmación, igual que ya pasaba con los equipos.
- Un grupo con equipos adentro no se puede eliminar: AgentDesk te dice cuántos tiene para que los muevas o los elimines primero. Cuentan también las conexiones SSH y RDP directas guardadas en esa carpeta. También en la consola web.
- Equipos Windows sin placa de video compatible (servidores, máquinas virtuales): ahora mandan la pantalla en video H.264. Antes el codificador de Windows no entregaba los cuadros y AgentDesk se quedaba con el modo por imágenes, más pesado. Requiere que el equipo remoto se actualice a esta versión.

## 0.4.29 — 2026-12-29

- Agregar equipo: si el ID ya está agendado, AgentDesk te avisa con qué nombre y en qué grupo está, apenas lo escribís. Desde el aviso podés ver el equipo o moverlo al grupo que elegiste. También en la consola web.
- Si no se puede agregar un equipo, el motivo se ve en la misma ventana. Antes la ventana se cerraba y el error se perdía.
- Instalador de Windows: volver a instalar encima ya no deja el equipo en «Asignando…» y sin conexión.
- Ajustes → General y Windows: «Reparar este equipo» rehace el servicio y conserva el ID. Si no alcanza, «Empezar con un ID nuevo» lo registra de nuevo; después hay que agendarlo otra vez.
- Imagen congelada en equipos Windows: si la captura rápida de pantalla deja de avisar los cambios (pasó en un Windows Server después de iniciar sesión con el visor conectado), AgentDesk lo nota en un par de segundos y sigue por otro camino, sin tener que reconectarse. Requiere que el equipo remoto se actualice a esta versión.

## 0.4.28 — 2026-12-28

- Inicio: «Recientes» muestra las mismas últimas conexiones que Dispositivos, también las SSH y RDP. Antes solo contaba las hechas escribiendo un ID, así que quedaba con conexiones viejas.
- Terminal SSH: al desconectar, si hay algo corriendo AgentDesk te muestra qué es y pregunta si dejás la sesión abierta en el servidor. Si no hay nada corriendo, se cierra sola. Vale para la pestaña, para cada consola y para la ventana entera.
- Al volver a conectarte al mismo servidor con el mismo usuario, volvés a la sesión que dejaste abierta, con todas sus consolas, también desde otra PC con tu cuenta de AgentDesk.
- Cada uno ve solo lo suyo: no se ofrecen las sesiones de otro usuario de Linux ni las de otro técnico que entre con la misma cuenta (por ejemplo, root).
- Si se corta la conexión y cerrás la pestaña, la sesión queda en el servidor y volvés a ella la próxima vez. El servidor necesita tener tmux instalado, como hasta ahora.

## 0.4.27 — 2026-12-28

- 🔑 Entrar a Windows: corregido en los equipos que muestran «Presiona Ctrl+Alt+Supr para desbloquear», como los Windows Server. Antes el botón se quedaba en esa pantalla y avisaba que la contraseña estaba mal. Requiere que el equipo remoto se actualice a esta versión.
- Si Windows no acepta el Ctrl+Alt+Supr, el aviso lo dice y no se escribe la contraseña.
- 🔑 Entrar a Windows solo: en «Usuario de Windows» hay una opción nueva, «Entrar solo al conectar». Si al conectarte Windows está pidiendo la contraseña, AgentDesk entra con la que guardaste, sin tocar nada. Viene apagada y se elige por equipo.
- Hace un solo intento por conexión. Si Windows no abre la sesión, queda en pausa hasta que entres con 🔑 o cambies la contraseña, para no bloquear la cuenta. Si bloqueás el equipo durante la sesión, no vuelve a entrar solo.
- Proxmox: desde la terminal de un contenedor o VM, el botón 🌐+ ahora guarda el servicio web y lo abre. Antes mostraba «Esta conexión SSH ya no está guardada».
- En un contenedor, «localhost» se abre desde adentro del contenedor, así anda aunque el programa escuche solo en 127.0.0.1 (como opencode). Usa socat, python3, bash o nc del contenedor; si no hay ninguno, va por la IP del contenedor.
- En una VM, «localhost» va a la IP de la VM (hace falta el qemu-guest-agent para conocerla) y el programa tiene que escuchar en esa IP, no solo en 127.0.0.1.
- Los servicios de cada VM se guardan en esta PC y aparecen la próxima vez que abrís su terminal.

## 0.4.25 — 2026-12-27

- 🔑 Entrar a Windows: al lado de «Entrar como…» ahora está «Cambiar», para corregir el usuario o la contraseña guardados sin buscarlos en el menú. Funciona también mientras espera la respuesta de Windows.
- Si Windows no acepta la contraseña, el aviso ofrece «Cambiar contraseña» ahí mismo.

## 0.4.24 — 2026-12-27

- 🔑 Entrar a Windows con un toque: si el equipo está bloqueado o pidiendo usuario, aparece el botón «Entrar como…» y AgentDesk escribe por vos el usuario y la contraseña que guardaste. Está en la app de escritorio, en Android y en el cliente web, para Windows y Windows Server.
- Se guardan cifrados en tu cuenta, uno por equipo y solo para vos; la contraseña guardada nunca se muestra. Se cambian o borran con ✏ al lado del botón en Android, o desde «Usuario de Windows guardado…» en «Más» (escritorio) o ⋮ (web).
- Nunca entra solo: cada toque es un único intento, para no bloquear la cuenta de Windows. Si la pantalla muestra a otro usuario, avisa antes de escribir.
- Requiere que el equipo remoto se actualice a esta versión y tenga AgentDesk instalado como servicio, y conectarse desde Dispositivos.
- Cliente web en iPad y iPhone: botón «Instalar» con los pasos para agregarlo a la pantalla de inicio. Instalado, el inicio de sesión y los equipos se abren dentro de la misma app.

## 0.4.23 — 2026-12-26

- Cliente web en el celular: el teclado ya no se esconde mientras escribís; se abre y se cierra solo con su botón. Ahora también manda bien el borrado y el texto con autocompletado.
- Cliente web en el celular: el dedo mueve el puntero como un touchpad (o toque directo, desde el menú ⋮). Pellizcá para acercar, dos dedos para clic derecho y tres para la rueda. La barra entra completa en la pantalla y hay teclas Ctrl, Alt, ⇧, ⊞, Esc y flechas a mano.
- Si la pantalla remota queda en negro, el cliente web lo avisa y ofrece «Despertar pantalla» y «Reconectar».
- Equipos Windows: mejoras para que la imagen se recupere sola después de un bloqueo, un cambio de usuario o un apagado del monitor, y sin el aviso falso de «Winlogon». Requiere que el equipo remoto se actualice a esta versión.

## 0.4.22 — 2026-12-23

- Servidores Linux: con la contraseña guardada, el doble clic (o Conectar) abre la terminal directo, sin mostrar la ventana de SSH. La ventana solo aparece si no hay contraseña guardada o si hay varios usuarios guardados y ninguno es el último que usaste.
- Si la contraseña guardada ya no sirve, la terminal te pide la nueva y la guarda.
- Para entrar con otro usuario: clic derecho en el servidor › «SSH con otro usuario…».

## 0.4.21 — 2026-12-23

- Proxmox: marcá con la estrella ⭐ las VMs y contenedores que más usás (al pasar el mouse o con clic derecho). Aparecen en «Favoritos», arriba de todo en Dispositivos, con su estado y doble clic para abrir la consola o terminal.
- Proxmox: arrastrá una VM o contenedor a cualquiera de tus carpetas (también a «Mis Dispositivos») para tenerla junto a los otros equipos de ese cliente. Siguen apareciendo también bajo su nodo.
- Para sacarla de la carpeta, arrastrala a «Proxmox» o clic derecho › «Sacar de…». Favoritos y carpetas se guardan solo en esta PC.

## 0.4.20 — 2026-12-22

- Invertir la conexión, como en TeamViewer: mientras controlás un equipo, tocá ⇆ en la barra y ese equipo pasa a ver tu PC (con control o solo mirando). Con «Volver a controlar» seguís donde estabas, sin reconectar.
- Funciona entre Windows, macOS y Linux. Del otro lado no hace falta cuenta ni contraseña, pero sí tener la app AgentDesk abierta; con QuickSupport no se puede.
- Si quien pidió una conexión no llega a entrar en 45 segundos, el equipo la da por terminada. Antes podía quedar «en sesión».

## 0.4.19 — 2026-12-20

- Informes › Proxmox muestra también los Proxmox registrados por SSH, sin agente: los nodos con su información se leen en el momento desde tu PC. Con el agente instalado en un nodo, además llegan los avisos a Notificaciones.
- En la lista de Proxmox, cada nodo dice cuántas VMs y contenedores tiene («2 VM · 1 LXC») en vez de «invitados».

## 0.4.18 — 2026-12-20

- Proxmox: consola y archivos de cada nodo (botones en la fila del nodo o doble clic), y archivos de los contenedores LXC con el administrador de archivos.
- Informes › Proxmox: estado del cluster y de cada nodo (quórum, CPU/RAM, si entra todo si se cae un nodo, almacenamiento, discos, ZFS, certificados, actualizaciones pendientes, invitados sin backup y tareas fallidas). Lo junta el agente de AgentDesk cada 5 minutos.
- Avisos en Notificaciones: nodo caído, sin quórum, almacenamiento lleno, disco con falla, certificado por vencer, backup fallido o sin backup en 48 h, reinicio pendiente y actualizaciones críticas (OpenSSH, OpenSSL, kernel, QEMU, Proxmox).
- Actualizar un nodo o todo el cluster de a un nodo: pone el nodo en mantenimiento, mueve las VMs, actualiza, reinicia si hay kernel nuevo, espera que vuelva y sigue con el próximo. Revisa quórum y espacio antes de empezar.
- Instalar el agente de AgentDesk en los nodos que elijas de un Proxmox registrado por SSH, para entrar desde afuera de la red. Si un camino no responde se usa el otro solo.
- Clic derecho en una VM o contenedor: migrar a otro nodo, clonar o crear desde plantilla, conectar por RDP o SSH a la IP del invitado.
- Tareas recientes del cluster con su registro, y panel web del Proxmox también por el agente.
- Administrador de archivos: copiar y pegar entre los dos paneles con Ctrl+C / Ctrl+V o con los botones del medio.

## 0.4.17 — 2026-12-19

- Proxmox: desde ➕ registrás un nodo o un cluster, por el agente de AgentDesk instalado en el nodo o por SSH directo con usuario y contraseña.
- Ves el árbol del cluster con sus nodos, máquinas virtuales y contenedores. Con doble clic abrís la consola de la VM o la terminal del contenedor, también en otros nodos del cluster.
- Con clic derecho: encender, apagar, reiniciar, sacar un snapshot o copiar la IP del invitado.

## 0.4.16 — 2026-12-19

- Sesiones activas: muestra solo las conexiones abiertas. Antes quedaban en la lista los intentos que el equipo había rechazado.
- La lista se actualiza sola al cerrar una ventana, y la hora de inicio es la de tu zona.

## 0.4.15 — 2026-12-19

- Actualización automática: un equipo con AgentDesk instalado ya no se actualiza mientras alguien está conectado a él; espera a que termine la sesión.
- Si el equipo remoto se reinicia, se actualiza o pierde el servidor, la sesión se reconecta sola. Antes quedaba cortada como si alguien hubiera colgado.
- Si del otro lado cierran la sesión, el aviso lo dice, en vez de prometer que se reconecta.

## 0.4.14 — 2026-12-19

- Conexión remota: si la conexión directa (P2P) pierde video y la imagen se congela o avanza a saltos, la sesión vuelve sola al relay en unos segundos. Antes solo volvía si la conexión directa se cortaba del todo. Funciona aunque el equipo remoto todavía no esté actualizado.
- Rendimiento: cada sesión guarda en el servidor un resumen cada 30 segundos (cuadros por segundo, demora, tiempo con la imagen congelada, si va directa o por relay) y el motivo de cada corte, para poder revisar un reclamo después. No incluye imagen, teclado, chat ni archivos, y se borra a los 14 días.
- Cuando se corta una sesión, el aviso ya no culpa siempre al equipo remoto: si fue esta PC la que se suspendió, lo dice.

## 0.4.13 — 2026-12-18

- Servicios web / proxy: cada servicio guardado se puede editar (lápiz) o eliminar (papelera, con confirmación) desde el popup de servicios, desde Propiedades del equipo y desde el diálogo de SSH directo.
- Clic derecho en la lista de dispositivos: solo abre el menú desplegable; ya no selecciona el equipo ni abre la ficha de la derecha. Para verla, usá «Mostrar detalles».

## 0.4.12 — 2026-12-18

- Pestañas de conexión: muestran el nombre con el que agendaste el equipo; si no está agendado, su ID en vez del nombre de host.
- Pestañas SSH de equipos sin agendar: nombre de host e IP de la red local (por ejemplo «cctv · 10.1.1.20 (SSH)»). SSH directo sin nombre guardado: el host o IP al que se conecta.

## 0.4.11 — 2026-12-18

- Android: la app AgentDesk se vuelve a instalar sin el bloqueo de Play Protect («puede solicitar acceso a datos sensibles»). Compartir la pantalla del teléfono pasa a una app aparte, AgentDesk QuickSupport para Android, que es solo para ver.
- Cliente web y Android: la versión instalada se ve arriba, al lado del nombre, y en el menú de la cuenta. Android muestra también la versión de cada equipo en la lista.

## 0.4.10 — 2026-12-18

- Cliente web: desaparece el cartel rojo «Inactivo» / «Hace N h» que aparecía arriba a la derecha; el estado de cada equipo vuelve a su fila de la lista.

## 0.4.9 — 2026-12-17

- Cliente web: terminal SSH en el navegador para los servidores Linux. En la consola, «Conectar» en un servidor Linux abre directamente la terminal.
- Cliente web: archivos del equipo (explorar, bajar, subir y bajar carpetas en zip), portapapeles, chat, información del equipo y acciones (bloquear, cerrar sesión, reiniciar).
- Cliente web: sonido del equipo con botón para silenciar, pizarra sobre la pantalla y video H.264 cuando el navegador lo soporta (si no, vuelve a la imagen de siempre).
- Cliente web: si el equipo rechaza la conexión ahora lo dice, en vez de mostrar un corte de red.
- Escritorio: las pestañas de conexión muestran el nombre que le pusiste al equipo en la agenda.

## 0.4.8 — 2026-12-17

- Cada usuario ve solo sus equipos y sus conexiones, como en TeamViewer (también los administradores). Los equipos de otros técnicos ya no aparecen en tu lista.
- Para conectarte a un equipo (por ID, SSH directo o RDP directo) tenés que iniciar sesión con tu cuenta. Si no la iniciaste, la app te la pide.
- Al iniciar sesión en una PC, ese equipo queda a nombre de tu cuenta.
- Cliente web: la ventana Compartir es igual a la del escritorio y hay un botón Sitio web.

## 0.4.7 — 2026-12-17

- Cliente web: en Dispositivos, el menú de una carpeta tiene «Compartir grupo» con permiso de solo lectura, lectura y escritura o control total, y se puede cambiar o quitar.
- Guardar la contraseña de un equipo en tu cuenta ahora también funciona cuando el equipo solo tenía la contraseña aleatoria: el servidor le pone una fija y guarda esa (escritorio y web).
- Compartir un grupo ya no te saca tu propio permiso.

## 0.4.6 — 2026-12-17

- Cliente web: la sección Dispositivos se ve y se maneja como en la app de escritorio, con el riel lateral de la app.
- Todas las apps siguen con el mismo número de versión.

## 0.4.5 — 2026-12-17

- Todas las apps quedan con el mismo número de versión (PC, Mac, Linux, Android y el cliente web).
- Cliente web: desde la consola, «Conectar» en un equipo abre la sesión directo en su propia ventana. Si instalás el cliente web como app, la ventana sale sin barra de direcciones.
- Cliente web: nuevo diseño con la estética de AgentDesk, lista de tus equipos y barra de herramientas que se esconde sola.

## 0.4.4 — 2026-12-16

- Android: nuevo «📱 Compartir esta pantalla». El teléfono muestra un ID y una contraseña, como QuickSupport, y aparece en el servidor como equipo. Desde AgentDesk en la PC te conectás con esos datos y ves la pantalla del celular.
- Android: con «AgentDesk · control» activado en Accesibilidad (se activa una vez), el técnico controla el teléfono desde la PC. Clic = tocar, arrastrar = deslizar, mantener = toque largo, rueda = desplazar, clic derecho o Esc = Atrás, clic del medio o Inicio = Inicio, F3 = Recientes, F4 = Notificaciones. Lo que escribe en el teclado de la PC va al campo activo, y Ctrl+C/X/V/A funcionan.
- Android: cada conexión pide aceptar en el teléfono, y después Android pide permiso para compartir la pantalla. La contraseña cambia después de cada sesión. Se puede cortar en cualquier momento desde la notificación.

## 0.4.3 — 2026-12-16

- Android: teclado completo. El botón ⌨ abre una fila con Ctrl, Alt, Shift y Windows (se marcan y valen para la próxima tecla), Esc, Tab, Enter, flechas, Inicio, Fin, RePág, AvPág, Supr, F1 a F12, Ctrl+Alt+Supr, Alt+Tab y bloquear. Lo que escribís con el teclado del teléfono llega letra por letra al instante.
- Android: portapapeles compartido. Lo que copiás en el equipo queda copiado en el celular y lo que copiás en el celular llega al equipo. El botón 📋 pega en el equipo (Ctrl+V) o escribe el texto letra por letra, útil en pantallas de inicio de sesión.
- Android: si el equipo tiene varios monitores aparece el botón 🖥 para elegir cuál ver.
- Android: si se corta la red (cambio de Wi-Fi a datos, túnel, ascensor), la sesión se reconecta sola sin volver a pedir la contraseña.
- Android: entrar con huella. Después de ingresar con tu contraseña, la app ofrece usar la huella la próxima vez; no hace falta volver a escribir contraseña ni código MFA. Cerrar sesión borra el acceso guardado.
- Android: video H.264 por hardware cuando el equipo lo ofrece: más fluido y gasta menos datos. Si el teléfono no puede decodificarlo, vuelve solo a la imagen de siempre.
- Android: archivos. El botón 📁 recorre las carpetas del equipo, baja archivos al celular (quedan en Descargas/AgentDesk) y sube archivos del celular a la carpeta que elijas.

## 0.4.2 — 2026-12-16

- Android: nuevo modo mouse (por defecto), como TeamViewer y AnyDesk. El dedo mueve un puntero sin hacer clic, así podés recorrer la pantalla con zoom. Toque = clic, doble toque = doble clic, doble toque y arrastrar = arrastrar, mantener o tocar con dos dedos = clic derecho.
- Android: con zoom, la vista sigue al puntero cuando llega al borde. Dos dedos hacen zoom y mueven la vista; tres dedos arriba o abajo son la rueda del mouse.
- Android: el botón 🖱/👆 de la barra cambia entre modo mouse y modo táctil (el dedo es el mouse), y la app recuerda la elección.

## 0.4.1 — 2026-12-16

- Las contraseñas de los equipos que guardás quedan en tu cuenta y te siguen a cualquier PC, Mac, Linux o celular donde inicies sesión. Las que ya tenías guardadas en esta PC se suben solas. El servidor las guarda cifradas y nunca las manda a los dispositivos.
- Equipos con el mouse configurado para zurdo: el clic izquierdo llegaba como derecho (desde la PC y desde el celular). Ahora se respeta el botón principal, como en TeamViewer.
- Android: desde la libreta se conecta igual que la PC, con tu sesión y sin pedir aceptación en el equipo. Si la cuenta no tiene la contraseña del equipo, la pide una vez y la guarda.
- Android: las consolas SSH usan el usuario y la contraseña de Linux guardados en tu cuenta y la contraseña de acceso del servidor; si falta algo, pide solo eso.
- Android: la app se actualiza desde adentro, como la de Windows. Al abrirla busca versión nueva (cada 6 horas como máximo) y ofrece instalarla; también está «Buscar actualizaciones» en el inicio y «Actualizar app» en la cuenta. Antes de instalar verifica la firma y el SHA-256. La primera vez Android pide permitir que AgentDesk instale apps.

## 0.4.0 — 2026-12-16

- Nueva app de AgentDesk para Android (8 o posterior), en Descargas. Conectás a un equipo con su ID y contraseña y lo manejás con el dedo: toque para clic, pulsación larga para clic derecho, arrastrar, y zoom o desplazamiento con dos dedos. Funciona en vertical y en horizontal.
- En Android hay teclado para escribir en el equipo remoto y botón Salir para cortar la sesión. La sesión también se cierra al dejar la app en segundo plano.
- La app de Android abre la libreta: ingresás con tu correo, contraseña y código MFA, y ves los grupos, la búsqueda, los favoritos y los recientes.
- Android trae terminal SSH para servidores Linux.
- Antes de mostrar el escritorio, Android verifica la identidad del equipo. Los equipos con Windows instalado como servicio ahora la presentan al conectar; actualizalos a 0.4.0 para conectarte desde el teléfono.

## 0.3.27 — 2026-12-14

- SSH a servidores Linux con contraseña de acceso de AgentDesk: abrir desde Recientes o desde el diálogo usa la contraseña guardada (antes la ignoraba y mostraba «cerrá la pestaña y volvé a abrir»). Si falta o cambió, la pestaña la pide ahí mismo y la guarda cifrada.
- RDP: si la contraseña guardada no entra, se abre directo el formulario avisándolo y la que escribas reemplaza a la guardada. Queda anotado en el log si se usó la guardada y por qué se cerró la conexión.
- Contraseñas guardadas: los campos muestran ●●●●●●●● «guardada» y nunca dejan ver la guardada; el ojo solo muestra lo que escribís.
- Mouse y teclado en conexiones lentas: el equipo remoto lee el mouse mientras manda la imagen (antes esperaba a terminar cada cuadro), el video baja calidad y cuadros más rápido cuando la línea se llena y la última posición del mouse siempre llega.

## 0.3.26 — 2026-12-14

- Barra de tareas de Windows: la vista previa de una pestaña ya no sale corrida con dos barras de pestañas; se ve la ventana tal cual, con la pestaña elegida.
- Recientes muestra de verdad las últimas 5 conexiones que hiciste, de cualquier tipo: equipos de la lista, por ID, SSH y RDP. Reabrir las pestañas al iniciar no las cambia de orden.
- Vista de lista: SSH y RDP aparecen como carpetas, igual que los grupos, y al elegirlas se listan sus conexiones como el resto de los equipos. Se llaman «SSH» y «RDP» (sin «directo»).
- Consolas SSH: AltGr+tecla escribe el carácter (por ejemplo AltGr+N = ñ con teclado inglés internacional) en vez de mandar un atajo.

## 0.3.25 — 2026-12-14

- Barra de tareas de Windows: al pasar el mouse por las miniaturas de una ventana con varias pestañas, la ventana cambia a esa pestaña y la vista previa la muestra marcada arriba.
- El aviso «actualizando de 0.3.X a 0.3.Y» queda a la vista hasta que el equipo vuelve en línea con la versión nueva. Entonces muestra un tilde verde y se va solo; si no vuelve en 5 minutos avisa.
- Recientes guarda las últimas 5 conexiones, la más nueva arriba. En la vista de árbol aparece como carpeta arriba de Mis Dispositivos (doble clic reconecta).
- Teclado: ya no se le cambia la distribución de teclado al equipo remoto; se respeta la suya. Si preferís que use la tuya mientras dura la sesión, está el tilde en Ajustes.

## 0.3.24 — 2026-12-13

- Al apoyar el mouse sobre la miniatura de una sesión en la barra de tareas de Windows se ve la sesión (escritorio o consola) en vez de una ventana gris "cargando".
- La barra de acciones de la conexión se esconde sola a los 3 s sin usarla, también en las consolas SSH. Queda una lengüeta arriba para volver a mostrarla y un botón para fijarla.

## 0.3.23 — 2026-12-13

- Ventana de conexión: la misma barra, con los mismos íconos y en el mismo orden, en escritorio remoto, QuickSupport, RDP directo y SSH directo. Lo que no aplica a un tipo no aparece.
- Nuevo botón Info: muestra el ID, la IP LAN, cuánto tiempo llevás conectado, los datos consumidos (bajada y subida), la latencia, la ruta y el equipo. Cada dato se copia con un clic. La IP, el puerto, la resolución y los textos de atajos ya no ocupan la barra.
- El botón de servicios muestra el nombre del primer servicio del equipo (por ejemplo «Proxmox»): un clic lo abre y la flecha muestra los demás. Si el equipo no tiene ninguno, el «+» abre un formulario para agregarlo y abrirlo sin salir de la sesión.
- Consolas SSH: las pestañas se ven siempre, aunque haya una sola consola, y el «+» para abrir otra está pegado a la última.
- RDP directo: la barra ahora flota arriba y se oculta sola, así la pantalla remota usa toda la ventana. Ctrl+Alt+Supr está en el menú del teclado y Cerrar sesión de Windows en «Más».
- Escritorio remoto: la calidad de la conexión es un punto de color junto al nombre. Pizarra, grabar y recursos pasaron al menú «Más» (si estás grabando se ve REC al lado del nombre).

## 0.3.22 — 2026-12-13

- RDP directo: ya conecta a los Windows Server con licencias de Escritorio remoto (RDS). Antes fallaba con «invalid security header flags» durante la licencia.
- RDP directo y SSH directo: las contraseñas guardadas ya no se borran solas al actualizarse la lista de equipos, así que no te las vuelve a pedir.
- RDP directo: la licencia que entrega el servidor queda guardada en esta PC (como en el Escritorio remoto de Windows) y no se pide una nueva en cada conexión.

## 0.3.21 — 2026-12-12

- Consolas SSH: Ctrl+Shift+V con una captura en el portapapeles la sube al servidor y pega la ruta, lista para Claude Code, Codex u opencode. También podés arrastrar archivos a la consola. Los archivos quedan en ~/.agentdesk/pegadas y se borran a los 7 días.
- Consolas SSH: Ctrl+Shift+T (o el botón +) abre otra consola en el mismo equipo sin volver a conectar ni pedir la contraseña. Ctrl+Shift+W la cierra y Ctrl+RePág/AvPág cambia entre ellas. Al reiniciar se vuelven a abrir todas.
- Consolas SSH: cuando un agente de IA termina o espera tu respuesta en una consola que no estás mirando, suena un aviso, la pestaña muestra un número y la ventana parpadea en la barra de tareas. La campana de la cabecera lo silencia.

## 0.3.20 — 2026-12-12

- Barra de tareas (Windows): al pasar el mouse por el icono de AgentDesk, las consolas SSH muestran lo que hay en la terminal, con sus colores, en vez de solo el nombre. Las sesiones de RDP directo también muestran su imagen.
- Dispositivos: podés ordenar las carpetas arrastrándolas, en árbol y en lista. Mis Dispositivos queda siempre primera y SSH directo / RDP directo al final. El orden se guarda en esta PC.
- Dispositivos en modo lista: la columna izquierda de carpetas se puede achicar o agrandar arrastrando su borde; doble clic la vuelve al ancho original. Si la lista queda angosta se ocultan Grupo, Versión y CPU para que se lean los nombres.

## 0.3.19 — 2026-12-11

- Servidores con Escritorio remoto: AgentDesk ya no se abre en cada usuario que entra por RDP. Arranca solo en la consola y siempre minimizado en la bandeja.
- Un solo AgentDesk abierto por equipo. Si otro usuario ya lo tiene abierto, te avisa en vez de abrir otro.
- Después de actualizarse vuelve a la bandeja; ya no aparece adelante de los usuarios. Tampoco salta al frente al terminar una sesión entrante.
- Conectar a un equipo Windows entra siempre a la consola. Se quitó la opción de entrar a la sesión de Escritorio remoto de otro usuario.

## 0.3.18 — 2026-12-11

- Dispositivos: las carpetas aceptan cualquier tipo de cliente. Podés arrastrar (o «Mover a») las conexiones SSH directo y RDP directo a cualquier carpeta, también a Mis Dispositivos. Se guardan solo en esta PC.
- Botón derecho sobre un equipo: Conectar (Contraseña de AgentDesk, Solicitar confirmación, Sesión de Windows, Transferir archivos), Mostrar detalles, Editar, Mover a, Color e icono, Enviar mensaje, Copiar ID y Eliminar.
- Botón derecho sobre SSH directo o RDP directo: ya no abre la configuración, abre un menú con Conectar, Editar, Mover a, Copiar dirección y Eliminar.
- Nueva columna Tipo con ícono: AgentDesk, QuickSupport, Agente Linux, SSH directo o RDP directo.
- Escape cierra los menús del botón derecho.

## 0.3.17 — 2026-12-09

- Mientras estás conectado a un equipo, ese equipo ya no se suspende ni apaga la pantalla. Al desconectar vuelve a su configuración de energía normal.
- Agenda: el + de cada carpeta ahora está pegado al nombre, a la derecha.
- RDP directo: al cerrar la pestaña te pregunta si querés Desconectar o Cerrar sesión de Windows, para no dejar sesiones abiertas. También hay un botón de cerrar sesión en la barra.
- Equipos Windows con agente: en «Sesiones de Windows» podés hacer que las sesiones RDP desconectadas se cierren solas a los 30 minutos.
- RDP directo: la carpeta compartida ya aparece en Windows, y la carpeta se elige con el explorador.
- Los menús y avisos que están encima de una sesión ya no hacen clic en lo que hay detrás.

## 0.3.16 — 2026-12-08

- RDP directo: portapapeles compartido. Copiá y pegá texto e imágenes entre tu PC y el equipo, y en Windows también archivos: copiás en el Explorador de un lado y pegás en el otro.
- RDP directo: carpeta compartida. Una carpeta de tu PC (Descargas\AgentDesk, o la que elijas en la ficha) aparece en el equipo remoto como la unidad «AgentDesk» (\\tsclient\AgentDesk). Desde la pestaña podés abrirla o mandarle archivos con un botón.
- Las dos cosas se activan o desactivan por conexión, en la ficha.

## 0.3.15 — 2026-12-08

- Nuevo: RDP directo. Agregá equipos Windows sin agente con host, usuario y contraseña (desde el + o "Agregar"), igual que el SSH directo. La contraseña queda cifrada en tu PC.
- La sesión RDP se abre en una pestaña de AgentDesk, con mouse y teclado (acentos incluidos). Ctrl+Alt+Fin envía Ctrl+Alt+Supr y un botón reconecta con la resolución de la ventana.
- La primera vez que te conectás se guarda el certificado del equipo. Si cambia, AgentDesk no se conecta y te avisa; desde la ficha podés olvidarlo.
- Esta primera versión todavía no comparte portapapeles, audio ni unidades.

## 0.3.14 — 2026-12-08

- Ahora podés subir y bajar archivos con los servidores Linux desde el explorador de archivos, igual que con los otros equipos. Usá el botón Archivos del servidor o el de la terminal SSH. También funciona con los equipos SSH directo y no vuelve a pedir la contraseña.
- Conectar a un equipo Windows vuelve a ir directo a la consola. Para entrar a una sesión RDP abierta, usá "Elegir sesión de Windows (RDP)…" en el menú Conectar.

## 0.3.13 — 2026-12-08

- Con AgentDesk instalado como servicio, copiar archivos o carpetas en el equipo remoto y pegarlos en el tuyo ahora funciona.
- Arrastrar archivos desde el escritorio o el Explorador remoto y soltarlos en una carpeta o en tu escritorio ahora funciona con el servicio.
- Al conectar a Windows, siempre podés elegir la consola o una sesión abierta. Si Ctrl+Alt+Supr no llega, el registro dice por qué.

## 0.3.12 — 2026-12-08

- Las notificaciones muestran el nombre con que tenés agendado el equipo y su ID, en vez del nombre de host que reporta el equipo. Lo mismo en Informes.

## 0.3.11 — 2026-12-08

- Con varias máquinas abiertas, la barra de tareas de Windows muestra una miniatura por sesión: un clic la trae al frente y la X la desconecta.
- En Mac, el menú del ícono del Dock lista las sesiones abiertas; en Linux, el menú de la bandeja.
- Agenda: el ID aparece junto al nombre, las columnas se acomodan al ancho de la ventana, hay un botón para copiar el ID y los equipos apagados muestran hace cuánto se desconectaron.

## 0.3.10 — 2026-12-08

- Ctrl+Alt+Supr ahora llega a la pantalla de bloqueo e inicio de sesión de Windows: lo genera el servicio de AgentDesk.
- Ctrl+Alt+Fin en el visor envía Ctrl+Alt+Supr al equipo remoto, como en Escritorio remoto.
- El equipo remoto Windows usa durante la sesión la misma distribución de teclado que tu equipo, y al terminar vuelve a la suya.
- Copiar archivos o carpetas en el equipo remoto y pegarlos en el tuyo funciona también con carpetas y archivos grandes, con progreso.
- En Windows podés arrastrar archivos desde la pantalla remota y soltarlos en una carpeta o en tu escritorio.

## 0.3.9 — 2026-12-08

- Teclado del control remoto como en TeamViewer: F1 a F12, Win y Cmd (solas o combinadas), AltGr, acentos y Ctrl/Shift/Alt mantenidos (Ctrl+clic, Shift+flechas) llegan al equipo remoto.
- Mientras la pantalla remota tiene el foco, los atajos del sistema (Win+E, Alt+Tab, Cmd+Tab, Cmd+Espacio) van al remoto y no al equipo propio. En Mac pide permiso de Accesibilidad.
- Ctrl+Alt+Supr real en Windows con el servicio instalado, y opción «Bloquear equipo» en Windows, Mac y Linux.
- Controlando una Mac, Cmd funciona como modificador de verdad. Opción «Intercambiar Ctrl ⇄ Cmd» entre Mac y Windows.
- Menú de atajos según el sistema remoto (Windows, Mac o Linux) y «Escribir el portapapeles» para pantallas de inicio de sesión.
- Linux: controlando desde Linux (X11) la ventana del visor toma el teclado, así Super y Alt+Tab van al remoto; como equipo remoto suma F13–F24, teclas multimedia y bloqueo de sesión.
- En Windows multisesión, elegí la consola local o el usuario de una sesión RDP abierta. La autorización aparece solo en la sesión elegida.
- AgentDesk recuerda el último usuario RDP elegido por equipo y lo destaca cuando hay una coincidencia única.

## 0.3.8 — 2026-12-03

- Al solicitar control remoto desde el menú contextual de un equipo de la organización, se envía el pedido sin contraseña del equipo y se muestra una animación hasta que la persona remota responda.
- Si un contacto quedó asociado a un equipo fuera de la libreta, se usa su ID de conexión.
- Se agregaron Ctrl + Alt + Tab y Ctrl + Alt + Supr al menú de atajos del visor.

## 0.3.8-beta.2 — 2026-12-03

- En equipos de la organización, «Control remoto (solicitar confirmación)» envía el pedido sin contraseña del equipo y muestra una animación mientras espera la autorización remota.

## 0.3.8-beta.1 — 2026-12-03

- Al solicitar confirmación desde el menú contextual, se muestra la espera y la respuesta del equipo remoto incluso con una contraseña guardada. Si el contacto quedó asociado a un equipo fuera de la libreta, se usa su ID de conexión.
- Se agregaron Ctrl + Alt + Tab y Ctrl + Alt + Supr al menú de atajos del visor.

## 0.3.7 — 2026-12-02
- Corrige un cierre inesperado al abrir una ventana de conexión (SSH o Escritorio Remoto) provocado por leer el estado de la ventana principal mientras se estaba creando la pestaña.

## 0.3.6 — 2026-12-02
- Desplegable **Proxys** dentro de la ventana de conexión (tanto en la barra superior de la terminal SSH como en la barra flotante de Escritorio Remoto): consultá los servicios configurados para ese equipo y abrí o cortá cada túnel en 1 clic sin salir de la sesión.

## 0.3.5 — 2026-12-02
- Actualización remota sin trabas en equipos no administrados: el botón Actualizar aparece siempre para equipos en línea desactualizados; si tenés la contraseña guardada en Propiedades la usa sola, y si no, abre un modal para pedirla al momento (con opción de guardarla o marcar el equipo como administrado).
- En el mismo modal muestra el comando manual (`sudo agentdesk-agent update` con botón Copiar para servidores Linux, o la indicación para clientes de escritorio) por si preferís actualizarlo directo en el equipo.

## 0.3.4 — 2026-12-02
- Proxy de servicios agendados por equipo (Windows, Linux, macOS y SSH directo): guardá puertos locales o de la LAN del cliente (Frigate :5000, Portainer :9443, Proxmox :8006, cámaras, paneles internos) en Propiedades y abrilos en 1 clic.
- Popup web limpio en modo aplicación (Edge/Chrome/Brave) conectado por túnel TCP multiplexado y cifrado de punta a punta, o prueba rápida de un puerto sin agendar.
- Barra y listado de túneles activos para reabrir el popup, copiar la dirección local o cortar el acceso al instante.

## 0.3.3 — 2026-12-01
- Equipos no administrados: para ver informes, la vista en vivo y los diagnósticos se pide la contraseña del equipo (vale 30 minutos; si está guardada, se usa sola). Nuevo botón «Administrar».
- Cuentas de usuario normal con alta por invitación de correo; aviso si tu correo todavía no está confirmado. Las contraseñas de cuenta tienen al menos 10 caracteres y la contraseña fija de un equipo al menos 8.
- La captura de pantalla solo sale con una sesión aceptada, y QuickSupport no ejecuta comandos fuera de una sesión.
- Archivos recibidos: tope real de 64 MB y como mucho 8 a la vez; el visor avisa qué archivo dejó el equipo remoto y dónde.
- El agente Linux se actualiza verificando el índice firmado, y Linux de escritorio se cierra y se vuelve a abrir solo al actualizar.
- Los tokens de conexión viajan en un encabezado, no en la dirección (no quedan en los registros de los proxies).

## 0.3.2 — 2026-11-30
- Las actualizaciones se instalan solas cuando nadie está conectado al equipo (Ajustes › «Instalar actualizaciones automáticamente», prendido por defecto). Si hay una sesión abierta, espera a que termine.
- Si una descarga automática falla (por ejemplo, sin red), reintenta cada 10 minutos hasta 3 veces.
- macOS: después de actualizar se borra la copia vieja de la app (unos 100 MB).

## 0.3.1 — 2026-11-30
- Estreno del canal beta: la 0.3.1 sale a la vez como estable y como 0.3.1-beta.1, con el mismo código.
- Ajustes › Versiones muestra siempre la versión instalada en este equipo y su canal, y con sesión, la estable y la beta publicadas por plataforma y qué versiones tienen los equipos.
- Las betas se llaman X.Y.Z-beta.N. Al tildar «Recibir versiones beta» el equipo instala la beta de su versión; al destildarlo vuelve a la estable.
- Si una versión vuelve atrás sola en algún equipo, el panel de Versiones lo muestra.
- macOS: la actualización se instala sola (reemplaza la app y la reabre) en vez de solo abrir el .dmg.
- Terminal SSH persistente: si se corta la conexión, se reconecta sola y volvés al mismo lugar con lo que estaba corriendo (usa tmux en el servidor; si no está, avisa).
- Al reiniciar o actualizar AgentDesk se vuelven a abrir las sesiones que tenías abiertas.
- La lista de equipos muestra la versión de cada uno y, si tenés la contraseña guardada, permite actualizarlo desde ahí.
- Linux: el panel de sesión del equipo controlado se achica bien a la pestaña (antes quedaba un recuadro azul grande) y ya no tapa la barra de tareas.
- Linux: el AppImage ya no se cierra al abrir en distros nuevas (CachyOS, Arch, Fedora): usa el libxkbcommon/libxcb del sistema.

## 0.3.0 — 2026-11-30
- Seguridad: el cliente verifica la identidad del equipo remoto en cada conexión cifrada y corta si no coincide con la que conoce (protege contra un servidor o relay en el medio).
- Inicio de sesión con la cuenta de la empresa (Entra ID, Google, LDAP/AD) y MFA obligatorio cuando el administrador lo activa.
- IA: detecta bien el sistema (Windows, macOS o Linux) y propone comandos de su shell; respuestas cortas en el chat, máximo dos comandos por respuesta y sin repetir, y ya no corre un diagnóstico completo ni saca captura en cada mensaje.
- IA: botón para resumir la conversación y dejarla registrada.
- Actualizaciones: canal beta por equipo o carpeta, y tilde «Recibir versiones beta» en Configuración. Si una versión nueva no arranca 3 veces seguidas, vuelve sola a la anterior.
- Copias de archivos reanudables: «Reanudar» sigue desde donde se cortó y cada archivo se verifica con SHA-256 al llegar.
- Audio de la sesión y voz con Opus: mejor sonido con un tercio del ancho de banda.
- Grabar la sesión: la persona del equipo tiene que aceptar y puede detenerla con REC en su panel. Se guarda en Videos/AgentDesk.
- Soporte: cada ticket muestra prioridad y plazo del SLA; ficha del ticket con notas internas, respuestas, tiempo trabajado y artículos sugeridos; informe de soporte en PDF.
- Calendario de técnicos en Soporte (día, semana y mes) con Google, Microsoft 365 o CalDAV, avisos de citas y detección de choques.
- Libreta: importar y exportar en CSV (con vista previa) y notas por equipo.
- QuickSupport se une a un ticket web con un enlace o un código de 8 dígitos; conectar desde un ticket pide ID, contraseña y que la persona acepte.

## 0.2.15 — 2026-11-30
- Mac y Linux reciben las actualizaciones: el aviso «Actualización disponible» ahora aparece también ahí (antes solo en Windows).
- Linux: la actualización reemplaza el AppImage completo y AgentDesk se vuelve a abrir solo.
- Mac: al actualizar se abre el dmg nuevo para arrastrar AgentDesk a Aplicaciones.

## 0.2.14 — 2026-11-30
- Servidores Linux: en Propiedades hay una sección «Terminal SSH» para guardar el usuario y la contraseña SSH (cifrada en el servidor) junto con la contraseña de sesión, y elegir cómo se abre la terminal: con el diálogo de siempre, entrando directo o con un login en la terminal.
- Login estilo consola en la terminal SSH: si falta el usuario o la contraseña, la terminal pide «login as:» y después la contraseña, como una consola.
- SSH directo: guardá host, puerto, usuario y contraseña de servidores sin agente y abrí la terminal con un clic. Aparecen en la libreta (lista y árbol), en Agregar y en el menú +. Se guardan cifrados en esta PC.
- Notificaciones, IA y el detalle del equipo ahora flotan encima de la pantalla en vez de achicarla: la tabla de equipos ya no pierde columnas ni corta los nombres.
- Agregar es más compacto, como el menú +, con Servidor Linux y SSH directo como opciones propias.

## 0.2.13 — 2026-11-30
- Seguridad: toda conexión pide el ID y la contraseña del equipo. Ya no se entra sin contraseña al reconectar desde Recientes, por ID o desde la libreta (solo la reconexión automática de una pestaña que se cortó sigue sin pedirla).
- La contraseña guardada en Propiedades se usa también al conectar por ID o desde Recientes.
- «Control remoto (solicitar confirmación)» ahora pide de verdad que la persona del otro equipo acepte (además de la contraseña): le aparece una ventana Aceptar/Rechazar y, si no contesta en 60 s, se rechaza.
- Clic derecho en un equipo → «Terminal remota» (Windows, Linux y Mac; en Mac usa bash).
- La terminal remota y las acciones que aprueba la IA piden la contraseña del equipo (la guardada se usa sola; queda abierta 30 min).

## 0.2.12 — 2026-11-30
- Mac y Linux: ya se puede escribir en el chat del panel de la sesión (antes el panel no tomaba el teclado).
- Linux: la ventana de AgentDesk muestra su icono arriba a la izquierda y en la barra de tareas.
- Linux: el panel de la sesión se achica al plegarlo y se ubica abajo a la derecha del monitor.

## 0.2.11 — 2026-11-29
- macOS: la primera vez que se abre AgentDesk (y cada vez que alguien se conecta sin permisos) aparece una guía para activar Grabación de pantalla y Accesibilidad, con un botón que abre el panel justo de Ajustes del Sistema. Se da cuenta sola cuando quedan activados y ofrece reabrir AgentDesk cuando macOS lo pide.
- macOS: si AgentDesk figura activado pero igual dice que falta el permiso (pasaba después de actualizar), «Restablecer» limpia el permiso viejo para volver a activarlo.
- macOS: las versiones nuevas se firman siempre con el mismo certificado, así los permisos ya no se pierden en cada actualización.
- AgentDesk QuickSupport para Mac muestra los mismos pasos de permisos.
- El técnico ve en la sesión qué permiso falta en el Mac y que la persona del otro lado está recibiendo la guía.
- Pizarra y puntero del técnico en Mac y Linux: lo que dibuja el técnico (y el puntero para señalar) ahora aparece en la pantalla del equipo, como en Windows. En Linux hace falta sesión X11.
- Se quitó el circulito azul que aparecía junto al puntero del mouse en la sesión remota.
- macOS: ya no aparece el aviso «macOS está bloqueando el mouse y el teclado» cuando el control funciona bien.
- Imagen corregida en pantallas de 1080 píxeles de alto (como 1920×1080): los colores salían corridos unas líneas hacia abajo y dejaban manchas bajo los iconos y el texto.
- En la ventana de conexiones, las pestañas se pueden cambiar de lugar arrastrándolas.
- Cada pestaña muestra el icono del sistema del equipo (Windows, macOS o Linux).

## 0.2.10 — 2026-11-29
- AgentDesk para Linux: un AppImage que anda en cualquier distro (Debian, Ubuntu, Fedora, Arch y derivadas) y trae su ffmpeg. Con --install queda el servicio de acceso desatendido, como en Windows.
- Desde un AppImage, «Instalar en este equipo» copia el AppImage completo.
- Agente para servidores Linux: se instala con un solo comando sin token y al terminar muestra el ID bien grande y la contraseña para agregarlo al cliente.

## 0.2.9 — 2026-11-29
- El estado En línea / Desconectado de los equipos cambia al instante: el cliente escucha los avisos del servidor en vez de esperar el refresco cada 20 segundos.
- Reconexión más rápida cuando un equipo vuelve (por ejemplo, después de actualizarse o de abrir la tapa): mientras espera, revisa el estado cada 3 segundos y reconecta apenas aparece en línea.
- Si para reconectar hace falta la contraseña del equipo, la ventana principal pasa al frente para pedirla (antes quedaba escondida detrás de la sesión).
- Texto del aviso «El equipo remoto se desconectó» corregido.

## 0.2.8 — 2026-11-29
- Actualizar equipos sin conectarte: en Informes, el botón de descarga del árbol actualiza todos los equipos en línea que tienen una versión vieja, y el de cada equipo actualiza solo ese. Los servidores Linux se actualizan con cualquier versión del agente; los equipos con Windows, desde la 0.2.8.
- Cuando el equipo remoto deja de responder (tapa cerrada, suspensión, sin red o reinicio), la imagen ya no queda congelada sin aviso: a los 5 segundos se ve «Sin respuesta del equipo» y a los 12 «El equipo remoto se desconectó», con un botón para cerrar la sesión. Se reconecta solo cuando el equipo vuelve.
- La versión de cada equipo se informa al conectarse, así Informes muestra la que tiene de verdad.
- El panel en vivo de un equipo con agente viejo dice qué versión tiene, en vez de «timeout esperando respuesta del agente».
- El icono del sistema operativo aparece a la derecha en las notificaciones y en el árbol de Informes.
- Monitoreo se reemplazó por «IA y automatización»: scripts, automatizaciones y calendario, configuración de IA, alertas y umbrales, y terminal remota. La salud de cada equipo está en Informes.

## 0.2.7 — 2026-11-29
- Una sola pestaña por equipo: si la conexión se corta y se reconecta, ya no queda una pestaña congelada al lado de la nueva.
- Si un equipo deja de responder (20 segundos sin imagen), la conexión se reconecta sola y reemplaza la pestaña colgada.
- Un doble clic en Conectar ya no abre dos sesiones al mismo equipo.
- Tener abiertas pestañas de otros equipos ya no cancela la reconexión automática.

## 0.2.6 — 2026-11-29
- Notificaciones del último día de todos los equipos de tus grupos (también los compartidos), con iconos para marcar como vista, ignorar (1 día, 1 semana, 1 mes o siempre) y borrar; se pueden borrar todas o solo las resueltas.
- Alertas preventivas con muestras de cada minuto de las últimas 24 h: CPU o RAM altas sostenidas 15 minutos, disco casi lleno (cada unidad) y disco que se llena rápido (aviso si se llena en menos de 7 días).
- El agente avisa errores SMART (falla anunciada, errores, temperatura, desgaste), pantallazos azules y kernel panic, apagados inesperados, errores de hardware, errores de lectura/escritura de disco, memoria agotada y reinicio pendiente hace más de 7 días.
- Informes nuevo: árbol de equipos por grupo con sus alertas; al elegir uno ves su salud en vivo (CPU, RAM, disco y GPU cada 1 segundo), gráficos de las últimas 24 h, alertas, actividad (sesiones, comandos y tareas), auditoría y alertas ignoradas, con un botón para volver a avisar todo.
- Para el panel en vivo y las alertas nuevas, los equipos tienen que tener AgentDesk 0.2.6 o posterior.

## 0.2.5 — 2026-11-29
- Podés eliminar equipos desconectados de la libreta (clic derecho › Eliminar, con confirmación).
- Limpieza automática: los equipos que no se conectan al servidor hace más de 90 días se borran y liberan su ID; los de QuickSupport, a los 7 días. Si vuelven a abrir AgentDesk, se registran de nuevo con otro ID y sin la contraseña fija.
- El estado de los equipos se actualiza solo cada 20 segundos, y se ve «Inactivo» cuando nadie usa el equipo hace 10 minutos o más.
- Wake-on-LAN: antes de mandarlo se fija si el equipo ya está encendido, y te avisa cuando aparece en línea.
- Pestaña de sesión más compacta: el LED va sobre el logo y el reloj en minutos y segundos; a los 999:59 la sesión se corta y hay que volver a conectarse. Queda 2 px por encima de la barra de tareas.

## 0.2.4 — 2026-11-29
- Este equipo aparece en Mis Dispositivos marcado como «Este equipo»: lo podés guardar en tu cuenta con un alias, fijarle contraseña y moverlo a un grupo.
- SSH con varios usuarios: los usuarios que usás en cada servidor Linux quedan guardados y se eligen con un clic.
- Podés recordar la contraseña de cada usuario Linux: se guarda cifrada en el servidor de AgentDesk, solo para vos, y la próxima vez entra directo.
- Arreglado: el diálogo de SSH ya no queda abierto (ni vuelve a aparecer) después de abrir la terminal.

## 0.2.3 — 2026-11-29
- Arreglado: al conectarte a otro equipo ya no aparece "Ya tenés una conexión abierta con…" de una conexión anterior (la reconexión automática seguía intentando aunque ya estuvieras conectado).
- Diagnóstico completo con medidores: el copiloto muestra CPU, RAM, disco y red en tarjetas, las 10 apps y los 10 servicios que más consumen, y los errores críticos de las últimas 24 h; la IA explica qué está mal debajo.
- La IA sabe qué revisar según el equipo: un contexto para Windows y otro para Linux (servicios, CPU, RAM, red, eventos del último día), editable en la configuración de AgentDesk AI.
- Respuestas de la IA más claras: estado con color, problemas ordenados por gravedad y recomendaciones, con títulos, listas y código.
- Historial de conversaciones estilo ChatGPT: ver las anteriores de cada equipo, retomarlas, empezar una nueva y abrir el chat en su propia ventana.

## 0.2.2 — 2026-11-29
- Instalador de Windows (recomendado para instalaciones desatendidas): asistente que instala AgentDesk en Program Files con un servicio. Así el técnico ve y acepta el UAC, la pantalla de bloqueo y las ventanas de administrador. Se desinstala desde Aplicaciones instaladas.
- En Descargas hay tres opciones: el instalador, el cliente portable (se instala después desde Ajustes › «Instalar en este equipo») y QuickSupport.
- Instalado, el equipo tiene un solo ID (el mismo que tenía) aunque haya un servicio y la ventana abiertos a la vez.
- Una sola conexión por equipo: si ya hay una abierta, te lleva a esa pestaña y lo avisa dentro de la sesión.
- La libreta se parece a TeamViewer: «Mis Dispositivos» por defecto, barra con +, diálogo Agregar, menú contextual con submenús y arrastrar equipos entre grupos.
- El panel de sesión del equipo controlado ya no tapa la marca de la barra de tareas.
- Se limpian las entradas repetidas de AgentDesk en Configuración › Barra de tareas.

## 0.2.1 — 2026-11-29
- Actualizaciones de seguridad (Monitoreo › Automatización › Políticas): un chequeo diario en todos los equipos lista los parches que faltan (Windows Update, apt, dnf, zypper) con su gravedad, y los cruza con el catálogo de vulnerabilidades que se están explotando de CISA. Si un equipo tiene una, queda en crítico.
- Se activa con un botón ("Activar chequeo diario"): crea la tarea, la firma y la programa todos los días a las 07:00 para todos los equipos, incluidos los que se sumen después.
- El resumen del día muestra los equipos con vulnerabilidades explotadas o parches críticos pendientes, con un botón para instalar las actualizaciones.

## 0.2.0 — 2026-11-29
- Automatización nueva (Monitoreo › Automatización): tareas listas para usar que completás con un formulario: instalar o desinstalar programas, descargar e instalar desde una dirección, revisar disco, limpiar temporales, salud del equipo, actualizaciones, reiniciar un servicio, destrabar la impresión y reiniciar el equipo. La IA también te escribe tareas nuevas.
- Ejecutá en muchos equipos a la vez: primero en un grupo de prueba, varios equipos en paralelo y freno automático si fallan demasiados. Los equipos apagados la reciben cuando vuelven (hasta 48 h).
- Políticas por grupo: una tarea cada X horas, todos los días o cada semana, con ventana de mantenimiento. Los equipos nuevos del grupo la heredan y ves cuántos dieron OK, aviso o crítico.
- Los chequeos que dan aviso o crítico abren una alerta con un botón para arreglarlo (o se arreglan solos si lo activás en la política).
- Asistente de administración: le pedís algo en castellano, arma el plan (tarea, equipos y cuándo) y vos lo aprobás. Al lado, el resumen del día con lo que hay que mirar.
- Seguridad: las tareas las firma un administrador con una clave que queda en su PC, y cada equipo solo ejecuta tareas firmadas. Las peligrosas o para más de 100 equipos las tiene que aprobar otro admin. Después de actualizar, abrí tus scripts y tocá "Guardar y firmar".

## 0.1.27 — 2026-11-29
- Una sola conexión por equipo: si ya tenés una pestaña abierta con ese equipo (desde la agenda, la lista, el ID o recientes), se trae al frente en vez de abrir otra. Las pestañas de ese equipo que ya se habían cortado se reemplazan.

## 0.1.26 — 2026-11-29
- Copiloto de la sesión: ya se puede escribir en el chat (el teclado no respondía).
- Terminal SSH: las teclas van a la terminal solo cuando está seleccionada, así el copiloto abierto encima recibe lo que escribís.

## 0.1.25 — 2026-11-29
- Actualizar el agente Linux por SSH desde AgentDesk ya no deja la instalación a medias: el agente se reinicia cuando el instalador terminó y la terminal integrada se reconecta sola cuando se corta la conexión.
- "Actualizar ahora" en el menú del agente corre en segundo plano, así sigue aunque se corte la sesión.
- AgentDesk muestra la versión real del agente de cada servidor Linux.

## 0.1.24 — 2026-11-29
- Terminal SSH integrada: conectar a un servidor Linux abre una pestaña dentro de AgentDesk, junto a las de Windows, con una terminal completa (colores, top/htop, nano, historial con la rueda). Copiás seleccionando, pegás con clic derecho o Ctrl+Shift+V. Si tenés una llave SSH en la PC entra solo; si no, te pide la contraseña. "En WezTerm" sigue disponible como alternativa.
- Copiloto IA dentro de la sesión: el robot de la barra de conexión abre un chat flotante que conoce el equipo conectado. Puede mirar la pantalla, revisar logs y diagnóstico, y proponerte comandos que corren en ese equipo solo cuando apretás "Ejecutar". Funciona en Windows y en las terminales SSH.
- Monitoreo: el selector de equipos muestra si están en línea o cuándo se vieron por última vez y recarga los datos al cambiar.

## 0.1.23 — 2026-11-28
- Varias conexiones a la vez se abren como pestañas en una sola ventana; cualquier pestaña se puede sacar a su propia ventana.
- Si se corta la conexión, se reconecta sola con la contraseña guardada o el acceso de la última hora; solo te pide la contraseña si cambió.
- Cerrar el visor o tocar Desconectar termina la sesión de verdad: ya no quedan sesiones "activas" fantasma.
- El aviso del equipo controlado, minimizado, quedó mínimo: logo, punto de estado y tiempo.
- Ajustes › General: tema con sol y luna, inicio con Windows con un tilde y ahora arranca minimizado en la bandeja.
- "Usuarios y roles" solo aparece para administradores; tocando "visor abierto" en Inicio traés las conexiones al frente.
- El botón de AgentDesk AI ahora es un robot junto a la campana de notificaciones.

## 0.1.22 — 2026-11-28
- Propiedades del equipo: la contraseña queda guardada (cifrada), los colores se eligen en círculos, el cambio de color funciona bien y el diseño está renovado.

## 0.1.21 — 2026-11-28
- Conectar a un servidor Linux (por ID, desde recientes o la libreta) abre SSH en vez del visor, que daba "403 Forbidden". La terminal se abre en WezTerm si está instalado (aceleración por GPU, copiar y pegar, pestañas) o en Windows Terminal.
- Agente Linux con menú: en el servidor, "sudo agentdesk-agent" abre un menú con el teclado (flechas y Enter) que muestra el ID y el estado, y permite cambiar o quitar la contraseña, actualizar, ver los mensajes del agente y desinstalar.
- El instalador del agente pide la contraseña de acceso; si lo reinstalás, Enter mantiene la que ya tenía.
- Agregar servidor Linux: además del comando, podés escribir el ID de un servidor ya instalado y agregarlo a la carpeta elegida.
- Cada carpeta de la libreta tiene un botón + para agregar equipos.
- Visor: la barra queda pegada arriba, se minimiza a una pestaña y se puede fijar con el pin.

## 0.1.20 — 2026-11-28
- Agregar servidor Linux: la ventana avisa en cuanto el servidor se conecta (con su ID) y tiene botón "Listo".
- Agente Linux: contraseña de acceso al instalarlo (la pregunta, o con --password); si está puesta, SSH la pide.
- En el servidor: "agentdesk-agent id" muestra el ID, "password" cambia la contraseña, "update" actualiza y "uninstall" lo desinstala. Además el agente se actualiza solo cuando sale una versión nueva.
- La documentación de la web explica cómo instalar el agente Linux y sus comandos.
- Seguridad: conectar a un equipo de la agenda pide su contraseña (verificada en el servidor); después hay reconexión rápida por una hora.
- Monitoreo: Rendimiento con tarjetas y procesos, Software instalado con buscador y todos los Servicios con filtros; la terminal se abre en una ventana aparte.
- Visor: se ve cuándo escribe el usuario remoto. El panel del equipo controlado queda pegado a la esquina, sobre la barra de tareas.

## 0.1.19 — 2026-11-28
- Información de sesión (Ajustes › AgentDesk AI): sesiones, minutos de soporte, equipos más atendidos y principales tipos de problemas de los últimos 7, 30 o 90 días, con el uso de ChatGPT a la vista.
- "Resumir" con IA: te dice qué problemas dominan, qué equipos piden más atención y qué conviene hacer.
- Revisión de salud con IA: elegís un grupo y la IA lee los logs de todos sus equipos en línea, marca cuáles tienen problemas y cómo resolverlos.
- El comando para instalar el agente en servidores Linux usa https.

## 0.1.18 — 2026-11-28
- Scripts y automatizaciones (en Monitoreo › Automatización): biblioteca de scripts PowerShell, cmd o bash; "Generar con IA" los escribe a partir de lo que querés lograr (ej. "actualizar Chrome en silencio").
- Ejecutá un script en un equipo, en un servidor Linux o en un grupo entero: corre en paralelo y muestra el resultado y la salida de cada equipo. Los equipos de otro sistema se omiten solos.
- Programá scripts para una vez, todos los días o cada semana a la hora que elijas. Desde el panel de cada equipo hay un botón para ejecutarle un script.
- Uso de ChatGPT a la vista: barras con el consumo de la ventana de 5 horas y de la semana, en el chat de IA y en su configuración.
- Dictado en el chat de IA: el botón de micrófono abre el dictado de Windows y escribe tu pregunta.
- Panel del equipo controlado: sigue el tema claro u oscuro, deja una pestaña visible al minimizarlo, bordes redondeados limpios y tamaño correcto al abrir el chat.
- El usuario del equipo controlado puede ver el puntero del técnico en su pantalla.
- Al hacer clic en el cuadro del ID aparecen tus últimas conexiones; al escribir se filtran por nombre o ID.

## 0.1.17 — 2026-11-28
- Servidores Linux: en "+" › "Agregar servidor Linux" se genera un comando para pegar en el servidor (curl … | sudo sh). Instala un agente liviano como servicio y el servidor aparece en el grupo elegido con un ícono de terminal.
- SSH sin abrir puertos: en un servidor Linux, "Conectar" (o el botón de terminal en su panel) abre una terminal con SSH a través del relay de AgentDesk. Recuerda el usuario por servidor.
- El agente Linux reporta inventario, métricas, servicios y logs (journalctl, systemd, kernel, discos), así que "Analizar logs con IA" y los comandos aprobados también funcionan en servidores.

## 0.1.16 — 2026-11-28
- Configuración de AgentDesk AI en una ventana propia: proveedor con íconos y desplegables para el modelo y el razonamiento. Nada se sale de su caja.
- Panel de chat IA más limpio: un solo desplegable "modelo · razonamiento" y el equipo de contexto en otro desplegable.
- Nuevo: "Analizar logs con IA" en el panel de cada equipo y en el chat. La IA lee errores recientes, servicios caídos, cierres inesperados y discos, y te dice qué problemas hay y cómo resolverlos.
- Inicio entra completo en la ventana sin barra de desplazamiento: Recientes y Sesiones activas quedan lado a lado (Sesiones activas siempre a la vista).
- Íconos según el sistema: logo de Windows, macOS y Linux en los equipos, y una terminal para los servidores Linux.

## 0.1.15 — 2026-11-28
- Libreta en vista árbol (botón de carpetas en Dispositivos): cada grupo es una carpeta con sus equipos adentro, se expande y contrae, con buscador y "Sin grupo" al final.
- Clic derecho en una carpeta: compartir el grupo, agregar equipos, renombrar y elegir el color de la carpeta.
- Una nubecita al lado de los grupos compartidos (los que compartiste vos y los que te compartieron).
- Doble clic en un equipo en línea conecta; clic derecho abre su menú de siempre.
- Los grupos propios y los compartidos con vos se separan bien en la columna de grupos.

## 0.1.14 — 2026-11-28
- Panel nuevo en el equipo controlado: quién está conectado, tiempo de sesión y botones de chat, micrófono, pizarra, borrar pizarra, pausar el control y cortar. Se puede minimizar al costado.
- Voz en la sesión: el técnico abre el micrófono desde la barra de la sesión y el usuario desde su panel. Mientras hay voz no se manda el audio del equipo, para evitar eco (mejor con auriculares).
- El usuario del equipo puede dibujar en su pantalla (trazos naranjas) y borrar la pizarra; el técnico lo ve en vivo. Clic derecho sale del modo dibujo.
- "Pausar control": el técnico sigue viendo la pantalla pero no puede mover el mouse ni escribir hasta que el usuario lo devuelva.
- Explorador de archivos: una carpeta sin permiso ya no cambia la ruta ni acumula subcarpetas; se queda donde estabas y muestra el error.
- Las funciones nuevas del panel necesitan esta versión en las dos puntas (cliente o QuickSupport).

## 0.1.13 — 2026-11-28
- Al tocar el aviso de actualización se abre una ventana con la versión nueva, las novedades y el botón "Actualizar y reiniciar".
- La versión instalada se ve abajo a la derecha del cliente.
- QuickSupport con tema claro y el mismo diseño que el cliente (riel con íconos a la izquierda). Ya no muestra el nombre del equipo.

## 0.1.12 — 2026-11-28
- Sitio web nuevo con la misma estética del cliente: página de producto, descargas, asistencia y documentación, con tema claro y oscuro.
- Descargas públicas: solo el cliente AgentDesk y QuickSupport.
- QuickSupport con el diseño nuevo: ID y contraseña grandes, acciones con íconos y aviso claro cuando alguien está conectado.
- El servidor se distribuye aparte: instalador para Windows y una línea de curl para Linux. Solo lo ve el administrador de la instancia en Descargas.
- Las cuentas nuevas se crean como usuarios normales salvo que el administrador elija otro rol; solo el administrador de la instancia puede crear otro administrador de instancia.

## 0.1.11 — 2026-11-28
- Explorador de archivos nuevo (botón de carpeta en la barra de la sesión): este equipo a la izquierda y el remoto a la derecha, con unidades, accesos a Escritorio/Documentos/Descargas, selección múltiple y arrastrar y soltar en los dos sentidos.
- Copias sin límite de tamaño, de carpetas completas, con barra de progreso, velocidad, tiempo restante y botón para cancelar. Si un archivo ya existe, elegís reemplazar, mantener ambos u omitir.
- Crear carpetas, renombrar y eliminar en los dos equipos. Atajos: F5 copiar, F7 carpeta nueva, F2 renombrar, Supr eliminar, Tab cambiar de panel.
- Al copiar archivos con Ctrl+C entre los dos equipos aparece un aviso con el progreso ("Recibiendo portapapeles · 58%") y se puede cancelar.
- El equipo remoto necesita esta versión (cliente, host o QuickSupport) para el explorador nuevo; con versiones anteriores se sigue pudiendo enviar archivos a su Escritorio.

## 0.1.10 — 2026-11-28
- Mucho menos delay: el visor mostraba cada imagen con varios segundos de atraso cuando la pantalla remota cambiaba poco. Ahora se ve al instante.
- Ctrl+C, Ctrl+V y los demás atajos de teclado funcionan en el equipo remoto.
- El fondo de pantalla del equipo remoto vuelve siempre a la normalidad, aunque la sesión se corte de golpe.
- Los datos de calidad de conexión del cliente y del equipo remoto se envían al servidor para seguir mejorando la velocidad.
- El cliente busca actualizaciones cada minuto mientras está abierto.

## 0.1.9 — 2026-11-28
- Actualizaciones automáticas del cliente: avisa cuando hay una versión nueva, muestra qué cambió y solo instala si aceptás.
- Cada actualización viene firmada por AgentDesk y se verifica (firma y SHA-256) antes de instalarla.
- La versión instalada y la búsqueda de actualizaciones están en Ajustes → Acerca de.

## 0.1.8 — 2026-11-28
- Arreglado: la sesión se colgaba a los pocos segundos cuando no se podía conectar directo (P2P): la imagen quedaba congelada y no andaban el mouse, el teclado ni la pizarra.
- Al cerrar la ventana de la sesión, la sesión termina de verdad: el equipo remoto deja de mostrarla activa y el contador de sesiones abiertas baja.
- Si el técnico se desconecta sin cerrar (corte de red, cierre forzado), el equipo remoto cierra la sesión solo a los 30 segundos.

## 0.1.7 — 2026-11-28
- La contraseña aleatoria de acceso es de un solo uso y cambia al terminar cada sesión.
- Bloqueo de un ID tras 8 contraseñas erróneas en 10 minutos.
- QuickSupport pide aceptar o rechazar cada conexión.
- El registro de equipos exige firma del host.

## 0.1.6 — 2026-11-28
- Diagnóstico de control remoto en el host y aviso cuando el equipo no puede recibir mouse o teclado.

## 0.1.5 — 2026-11-28
- El control remoto ya no se congela cada 10 segundos.
- Mouse correcto en equipos con varios monitores.
- La pizarra queda siempre visible sobre el monitor compartido.

## 0.1.4 — 2026-11-27
- Telemetría de calidad de conexión.

## 0.1.3 — 2026-11-27
- Conexión más rápida y sin cuelgues con el escritorio remoto quieto.

# AgentDesk · Revisión de producto y experiencia

15 de diciembre de 2026 · [Código revisado](https://github.com/jdolan-exalink/agentdesk-desk/tree/v0.3.27) · [Maqueta interactiva](ui-mockup/flujo-soporte.html)

## Prioridades actualizadas para 0.4.0

**Android debe salir junto con la versión 0.4.0.** El lanzamiento queda pendiente hasta contar con el cliente Android probado y disponible para distribuir. El README prevé un repositorio móvil separado. La planificación de Android debe comenzar en paralelo con escritorio.

Dispositivos es la primera vista a validar. En escritorio se mantienen el árbol, la lista, la ficha lateral y las ventanas de conexión independientes. En Android se proponen carpetas plegables, búsqueda, favoritos, recientes y una ficha táctil. Validar como mínimo el acceso a la libreta y la conexión, el control táctil, el teclado, la rotación, la reconexión y el cierre en equipos Android reales. Las acciones SSH, RDP y archivos de la maqueta son propuestas de alcance pendientes de validación.

El sistema de tickets se posterga. Las propuestas de soporte que siguen quedan como referencia futura.

## Propuesta inicial de soporte

**Una bandeja desde la que el técnico pueda resolver un caso completo.** Hoy ya se pueden reclamar tickets, abrir sesiones, computar tiempo, consultar el estado del equipo y generar resúmenes. La oportunidad es mantener el motivo de la consulta y las evidencias cuando el técnico cambia de pantalla. Conservaría el acceso rápido por ID en Inicio para quien trabaja sin tickets. Probaría la nueva bandeja dentro de Soporte antes de ofrecerla como inicio configurable.

En la maqueta, abrí el caso de la impresora, prepará la conexión, simulá el consentimiento, terminá la sesión y editá la resolución. Probá también cambiar de caso mientras esperás permiso. La demo usa datos ficticios en memoria. Recargar restablece todo.

## Base de la revisión

| Referencia verificada | Versión | Commit | Distancia desde HEAD |
|---|---|---|---|
| main local confirmado | 0.3.7 | 52b46bc | 0 |
| Archivos en edición | 0.3.9 en Cargo.toml | sin confirmar | 21 modificados y 4 nuevos antes de la revisión |
| [main en GitHub](https://github.com/jdolan-exalink/agentdesk-desk/commit/53c292bc1e727758e64276662775349b85605f11) | 0.3.16 | 53c292b | 50 commits |
| [release/0.3.27 y etiqueta v0.3.27](https://github.com/jdolan-exalink/agentdesk-desk/commit/b3a6ef47ff13a33c711d21cfc797c990a30aaa24) | 0.3.27 | b3a6ef4 | 92 commits |

**El contenido local previo a la revisión coincide con el [commit 1e98945](https://github.com/jdolan-exalink/agentdesk-desk/commit/1e989450a5d6eb7f7f82b80ba54a2cb9a4e0dbed), antecesor de la etiqueta.** Se verificó con git diff para los archivos rastreados, comparación de hashes para los cuatro nuevos y git merge-base para la ascendencia. Esto cubre los 25 archivos detectados por Git y excluye los ignorados. La etiqueta ya está disponible localmente. Un pull de main quedaría 42 commits por detrás.

Entre HEAD y la etiqueta cambian 317 archivos. Una simulación de fusión de tres vías sobre copias temporales dio 13 conflictos textuales, 5 archivos idénticos a la etiqueta, 5 con cambios ya incluidos, un alta con contenido distinto y un archivo solo local frente a la etiqueta. Este último, windows_sessions.rs, implementa una elección de sesión retirada en 0.3.19. Para seguir desarrollando conviene partir de v0.3.27 en una rama limpia y conservar esta carpeta, sin reaplicar el parche local. Para próximas entregas, verificar que la etiqueta estable llegue a main o documentar cuál es la rama de integración.

Alcance de escritorio y agentes del workspace Rust. Revisé el código de los recorridos, el protocolo, la estructura de pruebas, los cambios de versión y los workflows. Las capturas de docs corresponden a 0.1.2. Las observaciones de 0.3.27 se basan en su implementación, sin una sesión gráfica real ni mediciones con usuarios. El servidor vive en otro repositorio. Los objetivos que siguen son propuestas para validar.

## Verificación ejecutada en Windows

Se extrajo v0.3.27 con git archive en target/revision-0327, sin cambiar la rama de trabajo. La compilación completa de pruebas en Windows se detiene en [agent-linux](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/apps/agent-linux/src/main.rs#L610-L611) por el uso de permisos Unix. Esto no permite evaluar el funcionamiento del agente en Linux.

Con `cargo test --workspace --locked --offline --exclude agentdesk-agent --no-fail-fast` hubo **144 aprobadas, 2 fallidas y 13 ignoradas**. En el cliente GPUI pasaron 75 y se ignoraron 6. Al repetir los dos fallos por separado del resto del workspace fuera del entorno aislado, la lectura de RAM de RMM pasó y la prueba de H.264 volvió a fallar.

**Prioridad técnica antes de publicar.** [h264_encode_decode_roundtrip](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/crates/capture/src/h264.rs#L1571-L1595) espera un paquete Annex B por llamada. El codificador devolvió ausencia de paquete. Otra prueba del mismo archivo, línea 1614, contempla esa respuesta. Registrar el codificador y cuántos cuadros tarda en emitir el primer paquete. Comprobar salida y decodificación con un límite de cuadros, manteniendo la validación del color y la resolución. El fallo por sí solo no demuestra que una sesión real pierda video.

Se comprobó con Node la lógica de la maqueta para buscar, avanzar, impedir una resolución vacía y conservar el texto editado. Quedan pendientes el renderizado visual, las pruebas con usuarios y la validación de sesiones reales en Windows, macOS y Linux.

## Cambios de interfaz por prioridad

| Prioridad y esfuerzo relativo | Evidencia en v0.3.27 | Cambio y criterio de aceptación |
|---|---|---|
| Alta · bajo | [Inicio](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/apps/desktop-gpui/src/shell.rs#L1546-L1570) recorta a cuatro sesiones antes de contar y suma una unidad si hay visores, más los túneles. | Contar antes de recortar. Mostrar por separado sesiones, visores locales y túneles. Con seis sesiones, dos visores y un túnel, ver «6 sesiones · Ver todas», cuatro filas y los otros dos totales separados. |
| Alta · bajo | [Inicio](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/apps/desktop-gpui/src/shell.rs#L1418) usa cuatro entradas de connection_history. El [árbol](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/apps/desktop-gpui/src/shell.rs#L3771) usa recent_items con cinco destinos de distintos tipos. | Usar la misma fuente y acción de reapertura en Inicio, lista y árbol. Mantener el historial largo aparte. Probar una secuencia mixta de ID, SSH, RDP y equipos, con reinicio y un destino eliminado. |
| Alta · bajo | La [fila de soporte](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/apps/desktop-gpui/src/pages.rs#L1558-L1597) muestra código, estado literal, solicitante, prioridad y SLA. | Primera línea con categoría y motivo abreviado, segunda con cliente y equipo, estado traducido y vencimiento legible. Si no hay equipo, ofrecer «Vincular equipo». Poder elegir entre dos tickets del mismo solicitante sin abrirlos. |
| Alta · medio | [Lista de equipos](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/apps/desktop-gpui/src/shell.rs#L2545) y árbol ocultan acciones hasta seleccionar o pasar el puntero. La lista ya se adapta al ancho. | Mantener visible la acción principal de la fila enfocada y un menú «Más». Mostrar el tipo de destino en texto. Flechas para recorrer, Enter para abrir la ficha y Esc para volver al mismo punto. Conservar selección al cambiar entre árbol y lista. |
| Media · medio | [QuickSupport](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/apps/quicksupport/src/main.rs#L1062-L1212) ofrece ID y contraseña, código web y solicitud de ayuda. | Preguntar «¿Ya estás hablando con soporte?». Destacar compartir datos si ya hay técnico. Ofrecer «Tengo un código» y «Pedir ayuda» como caminos directos. Mantener visibles la identidad del técnico, los permisos solicitados y cómo finalizar. Probar con usuarios nuevos. |
| Media · bajo | La barra unificada ya se oculta y se puede fijar. La calidad se resume en un punto de color según el registro de cambios de 0.3.23. | Cuando la conexión se degrada, añadir «Conexión lenta» y acceso a Info. Al reconectar indicar equipo, etapa, intento y opción de cancelar. Reservar alertas persistentes para problemas que exigen intervención. |

## Tres apuestas de producto

### 1. Del ticket al cierre verificable · impacto alto, esfuerzo medio

El [protocolo](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/crates/protocol/src/lib.rs#L922-L966) ya relaciona equipo, sesión y ticket. El [resumen del visor](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/apps/desktop-gpui/src/viewer.rs#L2069-L2115) envía métricas de conexión, cantidad de mensajes y diagnóstico opcional, con ticket_id vacío. Esos datos solos no demuestran qué se solucionó.

1. Mostrar «Mis casos», «Sin asignar» y «Por vencer». Mantener el orden estable mientras se está seleccionando una fila.
2. Llevar el identificador de caso hasta la pestaña del visor. Volver al mismo ticket al terminar, incluso si hay dos sesiones del mismo equipo. Si la conexión falla, conservar el caso abierto y el borrador.
3. Registrar hechos con hora y origen, por ejemplo «se reinició el servicio» y «prueba de impresión correcta». Separar lo observado de lo escrito por el técnico. No adjuntar comandos completos, portapapeles o pantallas por defecto.
4. Preparar dos campos independientes, nota interna y respuesta al cliente. Permitir edición sin IA. Confirmar explícitamente antes de resolver. Si falta verificación, proponer «Esperando respuesta». Validar en servidor los estados permitidos y evitar duplicar tiempo al reintentar.

**Medición propuesta.** Comparar casos equivalentes antes y después. Buscar 25 % menos tiempo mediano entre terminar la sesión y cerrar el ticket sin aumentar reaperturas a siete días. Registrar también cancelaciones y errores de vinculación.

### 2. Incidentes agrupados por sede · impacto alto, esfuerzo alto

Si caen 15 equipos de una oficina en dos minutos, ofrecer un incidente con 15 afectados, primer y último evento, equipos que siguen en línea y evolución. Mostrar «Posible problema de sede» como hipótesis. Permitir separar excepciones y silenciar avisos derivados solo durante un plazo visible. Usar una sede explícita o configuración del técnico, porque una carpeta puede mezclar clientes. Aislar cada organización. Empezar con agrupación de lectura en el cliente y validar con el servidor la persistencia, asignación compartida y deduplicación.

**Prueba.** Simular dos sedes con el mismo nombre en organizaciones distintas y un equipo que continúa caído tras recuperarse su grupo. Deben quedar dos incidentes independientes y una excepción visible. Medir alertas revisadas por incidente y agrupaciones deshechas.

### 3. Despliegues graduales con comprobación · impacto alto, esfuerzo alto

Extender las tareas firmadas, las aprobaciones y la confirmación de versión ya disponibles. En una campaña de 100 equipos, mostrar los elegibles, empezar con cinco elegidos por el técnico y comprobar versión y retorno en línea. Ante un fallo del piloto, pausar y mostrar evidencia antes de ampliar. Separar pendientes sin conexión de errores. Conservar un identificador de ejecución por equipo para evitar repeticiones. Ofrecer reversión únicamente si existe un procedimiento probado para esa acción.

**Prueba.** Cerrar el cliente durante el piloto y volver a abrirlo. La campaña debe recuperar su estado y mantener la pausa. Requiere coordinación persistente en el servidor. Medir fallos por lote, equipos sin confirmar y tiempo hasta detectar un problema.

## Ingeniería y orden de entrega

| Etapa | Trabajo | Condición para avanzar |
|---|---|---|
| 1 · Coherencia | Unificar recientes, corregir los totales y enriquecer filas de soporte. Extraer funciones de presentación que se puedan probar sin abrir GPUI. | Pasan los casos de la tabla, con teclado, temas claro y oscuro, 1366×768 y escalas del 100 al 200 %. |
| 2 · Flujo | Pilotear la bandeja, el retorno al caso y la revisión del cierre con cinco técnicos. | Comparar tiempo, errores y reaperturas con la línea base. Comprobar dos casos simultáneos y consentimiento rechazado. |
| 3 · Escala | Probar en modo lectura la agrupación de incidentes. Instrumentar lista y árbol con 100, 1.000 y 10.000 destinos sintéticos. | Medir p95 de búsqueda, selección y desplazamiento. Si el renderizado por fila domina, indexar por ID y virtualizar las filas visibles antes de sumar más columnas. |
| 4 · Automatización | Despliegues por lotes con pausa, historial y recuperación. | Superar las pruebas de desconexión, fallo parcial y reintento sin duplicados. |

**Pruebas continuas.** El [workflow Windows](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/.github/workflows/build-windows.yml) compila los ejecutables y el [workflow Unix](https://github.com/jdolan-exalink/agentdesk-desk/blob/v0.3.27/.github/workflows/build-unix.yml) ejecuta pruebas de identidad y protocolo. Agregar pruebas de cliente, QuickSupport, host, RMM, Opus, captura y transporte por sistema compatible. Ejecutar el agente Linux en Linux. Usar el escenario sintético de apps/bench para comparar latencia y cuadros bajo carga con la versión anterior. Separar las pruebas que requieren escritorio, audio o permisos de las unitarias.

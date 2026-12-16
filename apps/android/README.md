# AgentDesk Android 0.4.0-alpha.1

Cliente de prueba para Android 8 o posterior. El paquete independiente
`ar.com.dolan.agentdesk.preview` se instala como **AgentDesk α**. El código
Android se mantiene provisionalmente aquí para validar los cambios junto
al protocolo Rust 0.3.27.

## Probar

1. Instalá `dist/android/AgentDesk-0.4.0-alpha.1.apk` desde una fuente de confianza.
2. Verificá el servidor en Inicio. Por defecto usa `https://agentdesk.dolan.com.ar`.
   Podés seleccionar otro origen HTTPS con certificado válido.
3. Elegí **Conectar por ID** con un equipo de prueba que tenga AgentDesk
   abierto. Ingresá el ID y la contraseña del equipo. Dejá activada la aceptación
   en destino. Para probar solo vista, desmarcá el control táctil.
4. Aceptá desde el equipo remoto. Probá giro de pantalla, zoom y desplazamiento
   con dos dedos, toque para clic, pulsación larga para clic derecho y arrastre.
   **Teclado** envía texto al pulsar Enviar. **Salir** cierra la conexión.
   La sesión también se cierra al dejar la app en segundo plano.
5. Para probar la libreta, ingresá con correo, contraseña y código MFA si aplica.
   Revisá grupos, alias, búsqueda, favoritos y recientes. Los cambios de favoritos
   y el registro de aperturas son locales a la cuenta y al teléfono.

La app usa el relay WSS del mismo servidor y verifica la prueba de identidad
Ed25519 del host en Noise XX. Solicita HybridTiles y limita la transmisión
inicial a 1280 px de ancho y 15 fps. La sesión directa requiere contraseña
incluso desde la libreta. No persiste la contraseña ni el token de cuenta.
La implementación actual envía el tercer mensaje Noise sin identidad persistente
del visor. No incorpora P2P, H.264, audio, portapapeles, SSH, RDP, archivos,
biometría, reconexión automática ni recepción de control en Android.

## Compilar en Windows

Con PowerShell 7 y JDK 21 en JAVA_HOME o indicado mediante `-Jdk`, ejecutar
desde la raíz del repositorio

```powershell
pwsh -File apps/android/build.ps1
```

En la primera ejecución descarga Android Platform 35, Build Tools 35 y las
dependencias Java. La compilación comprueba sus hashes, alinea el APK y verifica
su firma. La clave local en `target/android-sdk/preview.p12` es de prueba.
No publicar con ella. Para actualizar una instalación hay que conservar la
misma clave. Limpiar target puede eliminarla.

## Verificación

La prueba de interoperabilidad en `tests` usa un proceso Rust como extremo
remoto local con identidad efímera y la implementación Java del APK como
iniciador. Comprueba el intercambio Noise, la firma del equipo, las políticas
de transmisión, el ACK de video, mouse, Unicode y un mensaje de 150 000 bytes.
También comprueba una ida y vuelta de LZ4 en Java. Falta validar el APK en
un teléfono con un servidor y un equipo de prueba.

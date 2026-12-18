# Firma: sin parámetros usa la clave de prueba target/android-sdk/preview.p12 (solo desarrollo).
# Release: -Keystore o $env:AGENTDESK_ANDROID_KEYSTORE apuntan a la clave real, con la contraseña
# en un archivo (-KeystorePassFile o $env:AGENTDESK_ANDROID_KEYSTORE_PASS_FILE) o en la variable
# $env:AGENTDESK_ANDROID_KEYSTORE_PASS. La contraseña nunca pasa por la línea de comandos.
param([string]$Sdk, [string]$Jdk, [string]$Keystore, [string]$KeystorePassFile, [string]$KeyAlias)
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/../..").Path
if (!$Sdk) { $Sdk="$root/target/android-sdk" }
if (!$Jdk) { $Jdk=if(Test-Path "$HOME/tools/jdk-21/bin/javac.exe"){"$HOME/tools/jdk-21"}else{$env:JAVA_HOME} }
if (!$Keystore) { $Keystore=$env:AGENTDESK_ANDROID_KEYSTORE }
if (!$KeystorePassFile) { $KeystorePassFile=$env:AGENTDESK_ANDROID_KEYSTORE_PASS_FILE }
$release=[bool]$Keystore
if ($release) {
    if (!(Test-Path $Keystore)) { throw "No existe la clave de firma $Keystore" }
    if (!$KeyAlias) { $KeyAlias=if($env:AGENTDESK_ANDROID_KEY_ALIAS){$env:AGENTDESK_ANDROID_KEY_ALIAS}else{'agentdesk'} }
    $ksPass=if($KeystorePassFile){"file:$((Resolve-Path $KeystorePassFile).Path)"}elseif($env:AGENTDESK_ANDROID_KEYSTORE_PASS){'env:AGENTDESK_ANDROID_KEYSTORE_PASS'}else{throw 'Falta la contraseña de la clave release (KeystorePassFile o AGENTDESK_ANDROID_KEYSTORE_PASS)'}
} else {
    $Keystore="$Sdk/preview.p12"; $KeyAlias='preview'; $ksPass='pass:android'
}
$out="$root/target/android-build"
$dist="$root/dist/android"
$bt="$Sdk/build/android-15"
$jar="$Sdk/platform/android-35/android.jar"
$deps="$Sdk/deps"
New-Item -Force -Type Directory $Sdk,$out,$dist,$deps | Out-Null
function Invoke-Checked([string]$exe) {
    & $exe @args
    if($LASTEXITCODE -ne 0){throw "$exe failed ($LASTEXITCODE)"}
}
function Get-Artifact($url,$file,$hash) {
    if (!(Test-Path $file)) { Invoke-Checked curl.exe -fsSL --retry 2 $url -o $file }
    $algorithm=if($hash.Length -eq 40){'SHA1'}else{'SHA256'}
    if((Get-FileHash $file -Algorithm $algorithm).Hash -ne $hash){ throw "Hash mismatch $file" }
}
foreach ($pkg in @(@('platform-35_r02.zip','0bb560a90a7a2cbd0dd8348224d518b638fe7949','platform',$jar),@('build-tools_r35_windows.zip','af059bb67cf7786f45ee0db85e2d24985df1b4b6','build',"$bt/aapt2.exe"))) {
    if(!(Test-Path $pkg[3])){
        Get-Artifact "https://dl.google.com/android/repository/$($pkg[0])" "$Sdk/$($pkg[0])" $pkg[1]
        New-Item -Force -Type Directory "$Sdk/$($pkg[2])" | Out-Null
        Invoke-Checked tar.exe -xf "$Sdk/$($pkg[0])" -C "$Sdk/$($pkg[2])"
    }
}
$libs=@{
    'com/github/mwiede/jsch/2.28.9/jsch-2.28.9.jar'='C474D2EAEBC8B7D9FF019D9BEC37EDE5D8D9A102CEAE5FCEC39B79CEE0402C98'
    'org/signal/forks/noise-java/0.1.1/noise-java-0.1.1.jar'='2BBC531E5E31B3151269DBB7596548E3C884DED217AB6312C2D87591BFEA543B'
    'com/squareup/okhttp3/okhttp/3.14.9/okhttp-3.14.9.jar'='2570FAB55515CBF881D7A4CEEF49FC515490BC027057E666776A2832465AECA0'
    'com/squareup/okio/okio/1.17.5/okio-1.17.5.jar'='19A7FF48D86D3CF4497F7F250FBF295F430C13A528DD5B7B203F821802B886AD'
    'net/i2p/crypto/eddsa/0.3.0/eddsa-0.3.0.jar'='4DDA1120DB856640DBEC04140ED23242215A075FE127BDEFA0DCFA29FB31267D'
    'at/yawk/lz4/lz4-java/1.10.1/lz4-java-1.10.1.jar'='A58A84C4271E50DF4C96ED916CCB7E48A869F8ED9CDCDA1AD5D3D4C33B0214A3'
}
$jars=foreach($name in $libs.Keys){
    $path="$deps/$(Split-Path $name -Leaf)"
    Get-Artifact "https://repo.maven.apache.org/maven2/$name" $path $libs[$name]
    $path
}
$web="$out/assets"
New-Item -Type Directory -Force $web | Out-Null
foreach ($pkg in @(@('xterm','6.0.0','908E66E04AF6C8DC6B00DD3B54DE088E2E81E5ED866284FD6C2FB3C2D1C7A3F6'),@('addon-fit','0.11.0','26003B4517A132B64E4FF228FD88A5FDA3FFF5E606C76093F6DCFF772E9ECEC0'))) {
    $module=$pkg[0]
    Get-Artifact "https://registry.npmjs.org/@xterm/$module/-/$module-$($pkg[1]).tgz" "$Sdk/$module.tgz" $pkg[2]
    Invoke-Checked tar.exe -xf "$Sdk/$module.tgz" -C $out "package/lib/$module.js" package/LICENSE
    Copy-Item "$out/package/lib/$module.js" "$web/$module.js"
    Copy-Item "$out/package/LICENSE" "$web/$module-LICENSE.txt"
}
Invoke-Checked tar.exe -xf "$Sdk/xterm.tgz" -C $out package/css/xterm.css
Copy-Item "$out/package/css/xterm.css" "$web/xterm.css"
Copy-Item "$PSScriptRoot/terminal.html" "$web/terminal.html"
$classes="$out/classes-$([guid]::NewGuid().ToString('N'))"
New-Item -Type Directory $classes | Out-Null
$src=(Get-ChildItem "$PSScriptRoot/src" -Recurse -Filter '*.java').FullName
Invoke-Checked "$bt/aapt2.exe" compile --dir "$PSScriptRoot/res" -o "$out/res.zip"
Invoke-Checked "$Jdk/bin/javac.exe" --release 8 -encoding UTF-8 -cp "$jar;$($jars -join ';')" -d $classes $src
Invoke-Checked "$Jdk/bin/jar.exe" cf "$out/classes.jar" -C $classes .
Invoke-Checked "$Jdk/bin/java.exe" -cp "$bt/lib/d8.jar" com.android.tools.r8.D8 --min-api 26 --lib $jar --output $out "$out/classes.jar" $jars
if(!$release -and !(Test-Path $Keystore)){
    Invoke-Checked "$Jdk/bin/keytool.exe" -genkeypair -keystore $Keystore -alias preview -storepass android -keypass android -keyalg RSA -keysize 3072 -validity 3650 -dname 'CN=AgentDesk Local Preview'
}
# El nombre sale de android:versionName del manifiesto.
$ver=([xml](Get-Content -Raw "$PSScriptRoot/AndroidManifest.xml")).manifest.versionName
$qsVer=([xml](Get-Content -Raw "$PSScriptRoot/quicksupport/AndroidManifest.xml")).manifest.versionName
if($qsVer -ne $ver){ throw "quicksupport/AndroidManifest.xml tiene ${qsVer} y AndroidManifest.xml ${ver}; tienen que ir iguales" }
if($release){ New-Item -Force -Type Directory "$dist/release" | Out-Null }
# Dos apps con el mismo código: AgentDesk (conectarse a equipos; sin accesibilidad ni captura,
# para que Play Protect no la bloquee) y AgentDesk QuickSupport (compartir la pantalla del
# teléfono). Las clases Java siguen en ar.com.dolan.agentdesk.preview; --rename-manifest-package
# solo cambia el id de la app.
$apps=@(
    @{ manifest="$PSScriptRoot/AndroidManifest.xml"; dev='AgentDesk α'; label='AgentDesk'; id='ar.com.dolan.agentdesk'; devId=$null;
       apk=if($release){"$dist/release/AgentDesk-v$ver-android.apk"}else{"$dist/AgentDesk-$ver-preview.apk"} },
    @{ manifest="$PSScriptRoot/quicksupport/AndroidManifest.xml"; dev='AgentDesk QS α'; label='AgentDesk QuickSupport'; id='ar.com.dolan.agentdesk.quicksupport'; devId='ar.com.dolan.agentdesk.quicksupport.preview';
       apk=if($release){"$dist/release/AgentDesk-QuickSupport-v$ver-android.apk"}else{"$dist/AgentDesk-QuickSupport-$ver-preview.apk"} }
)
foreach($a in $apps){
    $manifest=$a.manifest
    $rename=@()
    if ($release) {
        $manifest="$out/AndroidManifest.$($a.id).xml"
        (Get-Content -Raw $a.manifest).Replace("android:label=`"$($a.dev)`"","android:label=`"$($a.label)`"") | Set-Content -NoNewline -Encoding utf8NoBOM $manifest
        $rename=@('--rename-manifest-package',$a.id)
    } elseif ($a.devId) {
        $rename=@('--rename-manifest-package',$a.devId)
    }
    Invoke-Checked "$bt/aapt2.exe" link --manifest $manifest @rename -I $jar -A $web -o "$out/unsigned.apk" "$out/res.zip"
    Invoke-Checked "$Jdk/bin/jar.exe" uf "$out/unsigned.apk" -C $out classes.dex
    Invoke-Checked "$bt/zipalign.exe" -f 4 "$out/unsigned.apk" "$out/aligned.apk"
    $apk=$a.apk
    Invoke-Checked "$Jdk/bin/java.exe" -jar "$bt/lib/apksigner.jar" sign --ks $Keystore --ks-key-alias $KeyAlias --ks-pass $ksPass --out $apk "$out/aligned.apk"
    Invoke-Checked "$Jdk/bin/java.exe" -jar "$bt/lib/apksigner.jar" verify --verbose $apk
    Invoke-Checked "$bt/zipalign.exe" -c 4 $apk
    Get-FileHash $apk | Format-List
}

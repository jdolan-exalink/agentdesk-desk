package ar.com.dolan.agentdesk.preview;

import android.content.SharedPreferences;
import android.hardware.biometrics.BiometricPrompt;
import android.os.Build;
import android.os.CancellationSignal;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyPermanentlyInvalidatedException;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.function.Consumer;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Entrar con huella o rostro: la sesión de la cuenta (token del servidor, válido 30 días y se
 * renueva al usarlo) se guarda cifrada con una clave del Android Keystore que solo se libera
 * con la biometría. Nunca se guarda la contraseña. Si se agrega una huella nueva, la clave se
 * invalida y hay que volver a ingresar con contraseña.
 */
final class Bio {
    private static final String KEY="agentdesk-login";
    private Bio(){}

    static boolean available(Main m){
        if(Build.VERSION.SDK_INT<28)return false;
        if(Build.VERSION.SDK_INT>=30){
            android.hardware.biometrics.BiometricManager bm=m.getSystemService(android.hardware.biometrics.BiometricManager.class);
            return bm!=null&&bm.canAuthenticate(android.hardware.biometrics.BiometricManager.Authenticators.BIOMETRIC_STRONG)
                ==android.hardware.biometrics.BiometricManager.BIOMETRIC_SUCCESS;
        }
        android.app.KeyguardManager km=m.getSystemService(android.app.KeyguardManager.class);
        return km!=null&&km.isDeviceSecure()&&m.getPackageManager().hasSystemFeature("android.hardware.fingerprint");
    }
    static boolean saved(SharedPreferences p){return p.contains("bio_token");}
    static void forget(SharedPreferences p){
        p.edit().remove("bio_token").remove("bio_user").remove("bio_uid").remove("bio_server").apply();
        try{KeyStore ks=KeyStore.getInstance("AndroidKeyStore");ks.load(null);ks.deleteEntry(KEY);}catch(Exception ignored){}
    }

    private static SecretKey key(boolean create)throws Exception{
        KeyStore ks=KeyStore.getInstance("AndroidKeyStore");ks.load(null);
        if(!create&&ks.containsAlias(KEY))return (SecretKey)ks.getKey(KEY,null);
        KeyGenParameterSpec.Builder b=new KeyGenParameterSpec.Builder(KEY,KeyProperties.PURPOSE_ENCRYPT|KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256).setUserAuthenticationRequired(true).setInvalidatedByBiometricEnrollment(true);
        if(Build.VERSION.SDK_INT>=30)b.setUserAuthenticationParameters(0,KeyProperties.AUTH_BIOMETRIC_STRONG);
        KeyGenerator g=KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES,"AndroidKeyStore");
        g.init(b.build());
        return g.generateKey();
    }

    private static void prompt(Main m,String title,Cipher cipher,Consumer<Cipher> then){
        BiometricPrompt p=new BiometricPrompt.Builder(m).setTitle(title).setSubtitle("AgentDesk")
            .setNegativeButton("Usar contraseña",m.getMainExecutor(),(d,w)->{}).build();
        p.authenticate(new BiometricPrompt.CryptoObject(cipher),new CancellationSignal(),m.getMainExecutor(),
            new BiometricPrompt.AuthenticationCallback(){
                @Override public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult r){then.accept(r.getCryptoObject().getCipher());}
                @Override public void onAuthenticationError(int code,CharSequence msg){
                    if(code!=BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED&&code!=BiometricPrompt.BIOMETRIC_ERROR_CANCELED
                        &&code!=13 /* BIOMETRIC_ERROR_NEGATIVE_BUTTON (no está en el SDK público) */)m.notifyUser(String.valueOf(msg));
                }
            });
    }

    /** Guarda la sesión (pide la huella una vez para cifrarla). */
    static void save(Main m,String token,String user,String uid,String server){
        try{
            Cipher c=Cipher.getInstance("AES/GCM/NoPadding");
            c.init(Cipher.ENCRYPT_MODE,key(true));
            prompt(m,"Confirmá tu huella para activarla",c,ok->{
                try{
                    byte[] sealed=ok.doFinal(token.getBytes(StandardCharsets.UTF_8));
                    m.prefs.edit().putString("bio_token",Base64.encodeToString(ok.getIV(),Base64.NO_WRAP)+":"+Base64.encodeToString(sealed,Base64.NO_WRAP))
                        .putString("bio_user",user).putString("bio_uid",uid).putString("bio_server",server).apply();
                    m.home();
                    m.notifyUser("👆 Listo: la próxima vez entrás con tu huella.");
                }catch(Exception e){m.notifyUser("No se pudo guardar el acceso con huella.");}
            });
        }catch(Exception e){m.notifyUser("Este teléfono no permite guardar el acceso con huella.");}
    }

    /** Pide la huella y devuelve el token guardado. */
    static void unlock(Main m,Consumer<String> then){
        try{
            String[] parts=m.prefs.getString("bio_token","").split(":");
            if(parts.length!=2)throw new IllegalStateException();
            byte[] iv=Base64.decode(parts[0],Base64.NO_WRAP),sealed=Base64.decode(parts[1],Base64.NO_WRAP);
            Cipher c=Cipher.getInstance("AES/GCM/NoPadding");
            try{c.init(Cipher.DECRYPT_MODE,key(false),new GCMParameterSpec(128,iv));}
            catch(KeyPermanentlyInvalidatedException e){
                forget(m.prefs);m.home();
                m.notifyUser("Cambiaron las huellas del teléfono. Ingresá con tu contraseña y volvé a activar la huella.");
                return;
            }
            prompt(m,"Entrar a AgentDesk",c,ok->{
                try{then.accept(new String(ok.doFinal(sealed),StandardCharsets.UTF_8));}
                catch(Exception e){forget(m.prefs);m.home();m.notifyUser("No se pudo leer el acceso guardado. Ingresá con tu contraseña.");}
            });
        }catch(Exception e){forget(m.prefs);m.home();m.notifyUser("No se pudo usar la huella. Ingresá con tu contraseña.");}
    }
}

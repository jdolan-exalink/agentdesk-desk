package ar.com.dolan.agentdesk.preview;

/**
 * AgentDesk QuickSupport para Android: la otra app, solo para compartir la pantalla del
 * teléfono con un técnico (como QuickSupport en Windows y macOS). Lleva el servicio de
 * captura que la app AgentDesk ya no declara. Es solo para ver: no declara el servicio de
 * Accesibilidad (HostInput), porque Play Protect bloquea las apps instaladas a mano que lo piden.
 */
public final class QuickSupport extends Main {
    private boolean started;

    @Override boolean quickSupport(){return true;}
    @Override String appName(){return "AgentDesk QuickSupport";}
    @Override String updateProduct(){return "android-quicksupport";}

    /** Al abrir la app arranca a compartir; después de «Dejar de compartir» solo muestra el estado. */
    @Override void home(){
        boolean start=!started;started=true;
        HostPage.open(this,start);
    }
    @Override public void onBackPressed(){moveTaskToBack(true);}
}

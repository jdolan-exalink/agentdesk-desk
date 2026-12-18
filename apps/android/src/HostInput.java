package ar.com.dolan.agentdesk.preview;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.GestureDescription;
import android.graphics.Path;
import android.os.Build;
import android.os.Bundle;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;

/**
 * Control remoto del teléfono. Android no deja que una app inyecte toques en otras: la única
 * forma sin root es un servicio de accesibilidad que la persona activa a mano en Ajustes
 * (como hacen AnyDesk, TeamViewer y RustDesk). El servicio no lee ni guarda nada de la
 * pantalla por su cuenta: solo ejecuta lo que manda el técnico durante una sesión aceptada.
 */
public class HostInput extends AccessibilityService {
    static volatile HostInput active;

    static boolean enabled(){return active!=null;}
    /** ¿La app declara este servicio? QuickSupport «solo ver» no lo trae (Play Protect bloquea
     *  las apps instaladas a mano que piden Accesibilidad). */
    static boolean declared(android.content.Context c){
        try{c.getPackageManager().getServiceInfo(new android.content.ComponentName(c,HostInput.class),0);return true;}
        catch(Exception e){return false;}
    }

    @Override protected void onServiceConnected(){active=this;}
    @Override public void onAccessibilityEvent(AccessibilityEvent e){}
    @Override public void onInterrupt(){}
    @Override public boolean onUnbind(android.content.Intent i){if(active==this)active=null;return super.onUnbind(i);}
    @Override public void onDestroy(){if(active==this)active=null;super.onDestroy();}

    /** Toque, toque largo o deslizamiento por los puntos (x0,y0,x1,y1,…) en píxeles de pantalla. */
    boolean gesture(float[] points,int count,long durationMs){
        if(count<1)return false;
        Path p=new Path();
        p.moveTo(Math.max(0,points[0]),Math.max(0,points[1]));
        if(count==1)p.lineTo(Math.max(0,points[0])+1,Math.max(0,points[1])); // un trazo de largo cero se rechaza en algunos equipos
        for(int i=1;i<count;i++)p.lineTo(Math.max(0,points[i*2]),Math.max(0,points[i*2+1]));
        long ms=Math.max(1,Math.min(GestureDescription.getMaxGestureDuration()-1,durationMs));
        try{
            return dispatchGesture(new GestureDescription.Builder()
                .addStroke(new GestureDescription.StrokeDescription(p,0,ms)).build(),null,null);
        }catch(RuntimeException e){return false;}
    }

    boolean global(int action){return performGlobalAction(action);}

    private AccessibilityNodeInfo field(){
        AccessibilityNodeInfo root=getRootInActiveWindow();
        if(root==null)return null;
        AccessibilityNodeInfo f=root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
        return f!=null&&f.isEditable()?f:null;
    }
    private static String current(AccessibilityNodeInfo f){
        if(f.isShowingHintText())return "";
        CharSequence t=f.getText();
        return t==null?"":t.toString();
    }
    private static boolean setText(AccessibilityNodeInfo f,String text,int cursor){
        Bundle a=new Bundle();
        a.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE,text);
        if(!f.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT,a))return false;
        select(f,cursor,cursor);
        return true;
    }
    private static void select(AccessibilityNodeInfo f,int start,int end){
        Bundle s=new Bundle();
        s.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT,start);
        s.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT,end);
        f.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION,s);
    }
    /** [inicio, fin] de la selección, acotados al texto (sin selección: al final). */
    private static int[] selection(AccessibilityNodeInfo f,String text){
        int s=f.getTextSelectionStart(),e=f.getTextSelectionEnd();
        if(s<0||e<0||s>text.length()||e>text.length())s=e=text.length();
        return new int[]{Math.min(s,e),Math.max(s,e)};
    }

    /** Escribe en el campo que tiene el foco (reemplaza la selección). false si no hay campo. */
    boolean type(String ins){
        AccessibilityNodeInfo f=field();
        if(f==null)return false;
        String t=current(f);int[] sel=selection(f,t);
        return setText(f,t.substring(0,sel[0])+ins+t.substring(sel[1]),sel[0]+ins.length());
    }
    /** Borra hacia atrás (forward=false, ⌫) o hacia adelante (Supr). */
    boolean erase(boolean forward){
        AccessibilityNodeInfo f=field();
        if(f==null)return false;
        String t=current(f);int[] sel=selection(f,t);
        int s=sel[0],e=sel[1];
        if(s==e){
            if(forward){if(e>=t.length())return true;e=t.offsetByCodePoints(e,1);}
            else{if(s==0)return true;s=t.offsetByCodePoints(s,-1);}
        }
        return setText(f,t.substring(0,s)+t.substring(e),s);
    }
    /** Mueve el cursor (flechas, Inicio/Fin dentro del texto). */
    boolean cursor(int delta,boolean toEdge){
        AccessibilityNodeInfo f=field();
        if(f==null)return false;
        String t=current(f);int[] sel=selection(f,t);
        int pos=toEdge?(delta<0?0:t.length()):Math.max(0,Math.min(t.length(),(delta<0?sel[0]:sel[1])+delta));
        select(f,pos,pos);
        return true;
    }
    boolean selectAll(){
        AccessibilityNodeInfo f=field();
        if(f==null)return false;
        select(f,0,current(f).length());
        return true;
    }
    /** Copiar, cortar o pegar en el campo con foco. */
    boolean edit(int action){
        AccessibilityNodeInfo f=field();
        return f!=null&&f.performAction(action);
    }
    /** Enter: en Android 11+ la acción del teclado (Buscar, Enviar, Siguiente…); si no, salto de línea. */
    boolean enter(){
        AccessibilityNodeInfo f=field();
        if(f==null)return false;
        if(Build.VERSION.SDK_INT>=30&&f.performAction(android.R.id.accessibilityActionImeEnter))return true;
        return f.isMultiLine()&&type("\n");
    }
}

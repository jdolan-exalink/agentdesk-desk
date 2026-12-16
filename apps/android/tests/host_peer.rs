// Visor de la PC (Rust) contra el host Java del teléfono (HostInterop.java).
use agentdesk_identity::{verify_noise_peer_proof,DeviceIdentity,NoiseHandshake};
use agentdesk_protocol::{ControlMessage as C,DataPacket as D,FrameEncoding,InputEvent as I,MouseBtn};
use std::io::{self,Read,Write};
fn recv()->Vec<u8>{
    let mut size=[0;4];
    io::stdin().read_exact(&mut size).unwrap();
    let mut buf=vec![0;u32::from_be_bytes(size) as usize];
    io::stdin().read_exact(&mut buf).unwrap();
    buf
}
fn send(bytes:&[u8]){
    let mut out=io::stdout();
    out.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
    out.write_all(bytes).unwrap();
    out.flush().unwrap();
}
fn main(){
    // El teléfono manda primero su clave pública registrada (lo que el visor recibe del servidor).
    let expected=String::from_utf8(recv()).unwrap();
    let path=std::env::temp_dir().join(format!("agentdesk-hostpeer-{}",agentdesk_identity::generate_high_entropy_token()));
    let me=DeviceIdentity::load_or_create(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let mut hs=NoiseHandshake::new_initiator().unwrap();
    send(&hs.write_message(&[]).unwrap());
    let p2=hs.read_message(&recv()).unwrap();
    let remote=hs.remote_static().unwrap_or_default();
    let peer=verify_noise_peer_proof(&p2,&remote).unwrap();
    assert_eq!(peer.as_deref(),Some(expected.as_str()),"identidad del teléfono");
    let proof=me.noise_peer_proof(hs.local_static_public());
    send(&hs.write_message(&proof).unwrap());
    let mut wire=hs.into_transport().unwrap();
    for pkt in [
        D::Control(C::Ping{ts_ms:77}),
        D::Control(C::StreamPolicy{max_width:1280,jpeg_quality:72,max_fps:15,auto_adapt:true}),
        D::Control(C::FrameAck{seq:25,decode_ms:4}),
        D::Control(C::RequestKeyframe),
        D::Input(I::MouseMoveNorm{x:0.25,y:0.75}),
        D::Input(I::MouseButton{button:MouseBtn::Right,pressed:true}),
        D::Input(I::MouseWheel{delta_y:-120}),
        D::Input(I::Key{vk:0x1B,pressed:false}),
        D::Input(I::UnicodeChar{ch:'ñ'}),
        D::Input(I::UnicodeChar{ch:'😀'}),
        D::Control(C::ClipboardText{text:"hola ñandú".into()}),
        D::Control(C::SpecialKey{combo:"Ctrl+Alt+Del".into()}),
        D::Control(C::Terminate{reason:"fin".into()}),
    ]{
        send(&wire.encrypt(&pkt.encode().unwrap()).unwrap());
    }
    // Respuestas del teléfono.
    match D::decode(&wire.decrypt(&recv()).unwrap()).unwrap(){D::Control(C::Pong{ts_ms})=>assert_eq!(ts_ms,77),o=>panic!("{o:?}")}
    match D::decode(&wire.decrypt(&recv()).unwrap()).unwrap(){
        D::VideoFrame(f)=>{assert_eq!((f.seq,f.timestamp_ms,f.width,f.height,f.encoding),(3,99,1080,2400,FrameEncoding::Jpeg));
            assert_eq!(f.payload.len(),150000);assert!(f.payload.iter().all(|b|*b==81));}
        o=>panic!("{o:?}")}
    match D::decode(&wire.decrypt(&recv()).unwrap()).unwrap(){
        D::Control(C::Chat{sender,text})=>assert_eq!((sender.as_str(),text.as_str()),("Teléfono","Atrás ⟵")),o=>panic!("{o:?}")}
    match D::decode(&wire.decrypt(&recv()).unwrap()).unwrap(){
        D::Control(C::ClipboardText{text})=>assert_eq!(text,"copiado"),o=>panic!("{o:?}")}
    match D::decode(&wire.decrypt(&recv()).unwrap()).unwrap(){
        D::Control(C::Terminate{reason})=>assert_eq!(reason,"chau"),o=>panic!("{o:?}")}
}

use agentdesk_identity::{DeviceIdentity,NoiseHandshake};
use agentdesk_protocol::{ControlMessage as C,DataPacket as D,InputEvent as I,VideoCodecPreference};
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
    let path=std::env::temp_dir().join(format!("agentdesk-interop-{}",agentdesk_identity::generate_high_entropy_token()));
    let registered=DeviceIdentity::load_or_create(&path).unwrap();
    let id=DeviceIdentity::load_existing(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(id.public_key_hex(),registered.public_key_hex());
    let mut hs=NoiseHandshake::new_responder().unwrap();
    hs.read_message(&recv()).unwrap();
    send(id.public_key_hex().as_bytes());
    let proof=id.noise_peer_proof(hs.local_static_public());
    send(&hs.write_message(&proof).unwrap());
    hs.read_message(&recv()).unwrap();
    let mut wire=hs.into_transport().unwrap();
    for pkt in [
        D::Control(C::VideoCodecPolicy{preference:VideoCodecPreference::HybridTiles}),
        D::Control(C::StreamPolicy{max_width:1280,jpeg_quality:72,max_fps:15,auto_adapt:true}),
        D::Control(C::FrameAck{seq:25,decode_ms:4}),
        D::Input(I::MouseMoveNorm{x:0.25,y:0.75}),
        D::Input(I::UnicodeChar{ch:'ñ'}),
    ]{
        assert_eq!(wire.decrypt(&recv()).unwrap(),pkt.encode().unwrap());
    }
    send(&wire.encrypt(&vec![81;150000]).unwrap());
}

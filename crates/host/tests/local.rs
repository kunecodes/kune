mod common;

use common::*;
use host::{Connection, Host, HostConfig, HostError};
use identity::Identity;
use protocol::{
    ClientMessage, Command, DeviceId, HostMessage, PairedDevice, ProtocolVersion, PublicKey, Reply,
    Timestamp,
};

#[tokio::test]
async fn a_second_host_on_the_same_database_is_refused_until_the_first_stops() {
    let (dir, host) = start();
    let config = || {
        let identity = Identity::load_or_create_in(dir.path()).unwrap();
        HostConfig::new(identity, dir.path().join("host.db"))
    };
    assert!(matches!(Host::start(config()), Err(HostError::Locked(_))));

    host.shutdown().await;
    let again = Host::start(config()).unwrap();
    again.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_local_socket_serves_this_device() {
    let (dir, host) = start();
    let path = dir.path().join("host.sock");
    let listener = host.listen_locally(&path).unwrap();
    let (tx, rx) = local_link::connect_channels::<ClientMessage, HostMessage>(&path)
        .await
        .unwrap();
    let mut client = Client::over(Connection { tx, rx });
    client.send(hello(ProtocolVersion::CURRENT)).await;
    assert!(matches!(client.next().await, HostMessage::Welcome { .. }));
    assert!(matches!(
        client.request(Command::ListHarnesses).await,
        Ok(Reply::Harnesses { .. })
    ));

    assert_eq!(
        client.request(Command::ListPairedDevices).await,
        Ok(Reply::PairedDevices { devices: vec![] })
    );
    let device = PairedDevice {
        id: DeviceId::generate(),
        name: "Laptop".into(),
        public_key: PublicKey::from_bytes([3; 32]),
        paired_at: Timestamp::now(),
    };
    host.paired_devices().insert(device.clone()).unwrap();
    assert_eq!(
        client.request(Command::ListPairedDevices).await,
        Ok(Reply::PairedDevices {
            devices: vec![device]
        })
    );

    drop(listener);
    assert!(matches!(
        client.request(Command::ListHarnesses).await,
        Ok(Reply::Harnesses { .. })
    ));
    host.shutdown().await;
    assert!(client.recv().await.is_none());
}

mod common;

use base64::prelude::{BASE64_STANDARD, Engine as _};
use common::*;
use host::FakeHarness;
use protocol::{
    Attachment, AttachmentKind, Command, ContentBlock, ErrorCode, HostPath, ItemKind, Reply,
};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really";

async fn upload(client: &mut Client, name: &str, bytes: &[u8]) -> Attachment {
    let command = Command::UploadAttachment {
        name: name.into(),
        data: BASE64_STANDARD.encode(bytes),
    };
    match client.request(command).await.unwrap() {
        Reply::Attachment { attachment } => attachment,
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn uploads_come_back_and_go_out_with_a_message() {
    let (dir, host) = start_with(|config| config.harness(FakeHarness::with_reply("Seen")));
    let mut client = Client::connect(&host).await;

    let image = upload(&mut client, "shot.png", PNG).await;
    assert_eq!(image.kind, AttachmentKind::Image);
    assert_eq!(image.name, "shot.png");
    assert!(same_dir(
        image.path.as_path().parent().unwrap().parent().unwrap(),
        &dir.path().join("attachments")
    ));
    let notes = upload(&mut client, "notes.md", b"# notes").await;
    assert_eq!(notes.kind, AttachmentKind::File);
    assert_eq!(notes.media_type, "text/markdown");

    let read = client
        .request(Command::GetAttachment {
            path: image.path.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        read,
        Reply::AttachmentData {
            media_type: "image/png".into(),
            data: BASE64_STANDARD.encode(PNG),
        }
    );

    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    let content = vec![
        ContentBlock::Text {
            text: "look".into(),
        },
        ContentBlock::Attachment(image),
        ContentBlock::Attachment(notes),
    ];
    client
        .ok(Command::SendMessage {
            thread_id: thread.id,
            content: content.clone(),
            message_id: None,
            steer: false,
            suggest: false,
        })
        .await
        .unwrap();
    client
        .follow(&mut state, |state| !state.items.is_empty())
        .await;
    assert_eq!(state.items[0].kind, ItemKind::UserMessage { content });
    host.shutdown().await;
}

#[tokio::test]
async fn only_stored_attachments_are_read_or_sent() {
    let (dir, host) = start_with(|config| config.harness(FakeHarness::with_reply("Seen")));
    let mut client = Client::connect(&host).await;
    let secret = dir.path().join("host.db");

    let err = client
        .request(Command::GetAttachment {
            path: HostPath::from(secret.as_path()),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);

    let (_root, thread) = fake_thread(&mut client).await;
    let forged = Attachment {
        kind: AttachmentKind::File,
        name: "host.db".into(),
        path: HostPath::from(secret.as_path()),
        media_type: "application/octet-stream".into(),
        size: 1,
    };
    let err = client
        .ok(Command::SendMessage {
            thread_id: thread.id,
            content: vec![ContentBlock::Attachment(forged)],
            message_id: None,
            steer: false,
            suggest: false,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidRequest);
    host.shutdown().await;
}

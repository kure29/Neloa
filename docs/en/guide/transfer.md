---
title: Sending and receiving files
---

# Sending and receiving files

## Sending

1. On the devices screen, select a **paired** device. The selected device gets a check mark; press the device or its check mark again to clear the selection. On desktop, you can also press an empty part of the device area.
2. Press Select files, or drag files straight into the window (macOS and Windows accept multiple files).
3. The pending list shows each file's name and size, and any file can be removed individually.
4. Press send.

The line above the send button tells you what this step will actually do, for example "sending 24.6 MB to Surface Laptop, end-to-end encrypted". When the button is unavailable, the same line explains why.

## Sending folders

On desktop, select or drop a folder. Sending creates a temporary ZIP containing the directory tree, empty directories and hidden files. Allow about as much free space as the folder occupies. Links and special files stop packaging. Queues containing folders use individual offers. The recipient unpacks the verified ZIP manually.

## Receiving

The receiving side never saves anything automatically. When both devices support batch consent, review the names, sizes and total before accepting or rejecting the entire batch. The decision covers each listed item once and expires after 30 minutes. Older devices still prompt for each file. Single-file offers show the following details.

- the sending device's name
- the file name and size
- SHA-256 verification status; the pre-transfer digest is also shown for compatible legacy peers

The transfer only starts once you choose Accept and save. Choosing Reject ends this transfer immediately and tells the sender.

## Where files land

An incoming file is first written to a temporary file and only published to the folder shown in the offer **after verification passes**. Change or reset the desktop destination in Settings. If the selected directory is missing, the transfer fails. The default is the `Neloa` folder under Downloads or the app’s Documents folder on iOS. Publication never overwrites an existing file — a name collision produces another name instead.

## Pause and continue

When both devices support pausing, the sender can pause or continue a file beside its progress bar. The receiver sees the paused state. The connection and send slot remain active and either side can cancel. Network changes or suspending the app can still interrupt the transfer.

## Resume after a disconnect

When both devices support resume, the receiver keeps up to eight interrupted files for 30 minutes each. Leave the receiving app running and resend a file of the same name and size from the same device. Accept it again in the same folder. Both peers check the existing bytes using incremental SHA-256 and restart from zero on a mismatch. The entire file still has to pass verification.

Cancelling on the receiver discards the current partial file. Older devices start over. Resume state is lost on restart. After an abnormal exit you may need to remove leftover `.neloa-*.part` files manually.

## Queue, cancel, retry

- All destinations and batches share one outgoing queue. Desktop devices send up to two files at a time and mobile devices send one.
- Files get a slot in queue order. Queued files do not connect to the peer or use up the time to accept. Scroll the transfer panel to cancel any queued file.
- If the peer's pairing key or selected transport changes while a file is queued, check the pairing and transport before sending again.
- Active transfers appear in a floating panel with direction, stage, percentage, transferred bytes, and current speed.
- Every transfer can be cancelled on its own.
- A send that failed or was interrupted keeps a Retry button in [transfer history](/en/guide/transfer#transfer-history).

The transfer stage names what is happening right now: waiting for the peer to accept, encrypting and sending, receiving and decrypting, or verifying and writing. Transfers involving an older peer without streaming verification also show a checksum stage first.

## Integrity verification

Between updated peers, the sender computes SHA-256 while it reads, encrypts, and sends the file, then commits the digest in the authenticated completion message. The receiver computes its own digest in parallel and publishes the final file only when they match. This avoids reading the complete source twice just to precompute the digest. Transfers with an older peer automatically retain the pre-hash compatibility flow.

Which means: **"completed" means completed after verification.**

## Transfer history

The history screen keeps recent results with direction, file name, peer device, size, time, and status (completed / failed / cancelled / rejected). Plain-text clipboard events are recorded there too, but only the peer, direction, byte count, and time are kept — never the body.

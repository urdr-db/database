- `urdr-server`: administrators can copy a backup off the server's machine and back
  (PR-06, decision `backup-transfer`, protocol 1.19): `TransferBackup` and
  `BackupTransfer` list a backup's files, read them in pieces and upload them as a
  new backup; `urdr backup DATABASE FOLDER [--id ID]` and `urdr upload-backup FOLDER
  DATABASE`, `\download-backup` and `\upload-backup` in the shell,
  `download_backup` and `upload_backup` in `urdr-client`, and `downloadBackup` and
  `uploadBackup` in the TypeScript client for Node.js.

- Studio: Settings › Backups copies a backup off the server and back (PR-06,
  decision `backup-transfer`). Administrators download one into a folder (Chrome,
  Edge, the desktop app) or as a zip (other browsers), and Upload a backup sends
  such a folder to the server as a backup to restore. The TypeScript client's new
  `downloadBackupTo` and `uploadBackupFrom` copy through any sink or source;
  `downloadBackup` and `uploadBackup` use them.

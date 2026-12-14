# OpenOutlookRust Privacy Policy

**Effective Date:** December 13, 2026

OpenOutlookRust (`https://github.com/russellmm/OpenOutlookRust`) is a local-first, open-source desktop email, calendar, and contacts client.

## 1. Data Accessed via Google & Microsoft APIs
When you sign in with a Google (Gmail) or Microsoft (Outlook.com / Microsoft 365) account, OpenOutlookRust requests OAuth 2.0 permissions strictly to synchronize and manage your own mailbox, calendar, and contacts directly between your computer and your email provider:
- **Gmail (`https://mail.google.com/`, `openid`, `email`, `profile`):** Read, organize, label, draft, and send email messages in your Gmail account and synchronize them to your local offline mirror.
- **Microsoft Graph (`Mail.ReadWrite`, `Mail.Send`, `Calendars.ReadWrite`, `Contacts.ReadWrite`, `User.Read`, `offline_access`):** Read and manage your Microsoft mail, calendar events, reminders, and contacts.

## 2. Local-Only Storage & No Third-Party Servers
- **No developer servers:** OpenOutlookRust does **not** operate any backend, proxy, analytics, or telemetry servers. All network requests go directly from your desktop machine to Google or Microsoft APIs.
- **Local mailbox mirror:** Synchronized messages and settings are stored exclusively on your own computer in local `.pst`, `.sync`, and configuration files.
- **Credential security:** OAuth access and refresh tokens are stored exclusively in your operating system's credential store (Windows Credential Manager or Linux Secret Service) and are never transmitted to any third party.
- **Logs:** Local diagnostic logs (`openoutlook-rust.log`) stay on your machine and redact bearer tokens and OAuth secrets.

## 3. Data Sharing & Google API Services User Data Policy
OpenOutlookRust does not sell, share, rent, or transfer your Google or Microsoft user data to any third party, nor does it use your data for advertising or AI/ML model training.

OpenOutlookRust's use of information received from Google APIs adheres to the [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the Limited Use requirements.

## 4. Data Retention & Deletion
All synchronized data resides solely on your local device. You may revoke OpenOutlookRust's access at any time from your Google Account ([myaccount.google.com/permissions](https://myaccount.google.com/permissions)) or Microsoft Account security settings, and delete your local mirror and configuration files from your computer.

## 5. Contact
For questions regarding this privacy policy, open an issue at `https://github.com/russellmm/OpenOutlookRust` or contact the developer listed in the application's OAuth consent screen.

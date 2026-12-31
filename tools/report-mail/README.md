# Reports by email

Tilvo Smart Bills sends crash reports and feedback to a small Google Apps Script, and the script mails them to the
Google account that owns it. The app holds no password and no email address, only the address of the script.

## Set up once

1. Sign in to the Google account that should get the mails and open <https://script.google.com>. Click **New project**.
2. Delete what is there, paste all of [`Code.gs`](Code.gs), and save.
3. Choose **sendSample** next to **Run**, click **Run**, and allow the permissions. A sample mail arrives.
   Google may warn that the app is not verified, because it is your own script: **Advanced**, then **Go to …**.
4. Click **Deploy > New deployment**, choose type **Web app**, set **Execute as** to **Me** and **Who has access**
   to **Anyone**, and click **Deploy**.
5. Copy the **Web app URL**. It ends in `/exec`.
6. In this repository on GitHub, open **Settings > Secrets and variables > Actions**, click
   **New repository secret**, name it `TILVO_REPORT_URL` and paste the address.

Builds made after that can send reports. A build without the secret keeps reports on the shop's PC.

After changing the script, use **Deploy > Manage deployments > Edit > New version**, so that the address stays the same.

## Website contact form

`docs/contact.html` can use the same script. Put the web address into `data-send` of its form. The form stays hidden
while that is empty. Those mails start with `[Tilvo contact]`, and **Reply** goes to the visitor.

## Good to know

- Subjects start with `[Tilvo crash]`, `[Tilvo feedback]` or `[Tilvo contact]`, so a Gmail filter can label them.
- The address is inside the app, so someone could find it and send false reports. The script only ever mails its
  owner, stops before Google's daily mail limit, and marks the text that came from outside. If an assistant such as
  Gemini works on these mails, let it suggest, and check before it changes or sends anything.
- If the address is misused, archive the deployment, make a new one, and update the secret.

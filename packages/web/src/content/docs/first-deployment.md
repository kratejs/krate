---
title: Deploy Your First Site
description: Build the reading list, test the production output and publish the static site.
---

# Deploy Your First Site

The reading counter runs in the browser, so you can publish the project on
a static host.

## Check the production build

Stop the dev server with Ctrl+C. From the project root, run these commands.

```sh
npm run build
npm run serve
```

Open the address printed by the server. Follow the Books link, reload the
page and click **Finished a book**. Verify that the styling and counter both
work. Stop the preview server with Ctrl+C.

## Publish the static files

For a static Netlify deployment, prepare the output with the project's CLI.

```sh
npx krate deploy --target netlify --static-only
```

Upload the resulting `dist/` folder through Netlify's manual deploy interface.
Keep server files such as `dist/.krate/` out of any public upload.
Open the published `/books/` address in a fresh tab to check direct navigation.

If you add server actions, request-time rendering or API routes, choose a
[server deployment target](/docs/guides/deployment/) instead.

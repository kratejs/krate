---
title: Installation
description: Create a Krate project and run the React starter locally.
---

# Installation

Build a small reading list with a button that counts the books you've finished.
You'll add a route, style the page and publish it as a static site.

## Create the project

Use Node.js 22 or later with npm. Run these commands in a directory where
you want to create a new project.

```sh
npx create-krate-app@latest reading-list --template react --no-tailwind
cd reading-list
npm install
npm run dev
```

Skip optional add-ons for this walkthrough. Open the local address printed by
the dev server, usually [localhost:3000](http://localhost:3000). You should see
the starter homepage with links to Home and About.

## Check hot reload

Change the heading in `src/pages/index.tsx` to **My reading list** and save.
The browser should show the change. Leave the server running while you edit.

If you prefer signals or want the dashboard starter, see the
[starter walkthrough](/docs/getting-started/).

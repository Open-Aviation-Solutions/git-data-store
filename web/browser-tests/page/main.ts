// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// An application as small as one can be, which takes the package as built, by
// its name, as the README says to, over the made-up host.

import "@ionic/core/css/core.css";
import "@ionic/core/css/structure.css";
import "@ionic/core/css/typography.css";
import "@ionic/core/css/padding.css";
import "@ionic/core/css/palettes/dark.system.css";
import "@open-aviation-solutions/git-data-store-ui/sync-icons.css";

import { initialize } from "@ionic/core/components";
import { defineCustomElement as defineAlert } from "@ionic/core/components/ion-alert.js";
import { defineCustomElement as defineApp } from "@ionic/core/components/ion-app.js";
import { defineCustomElement as defineButton } from "@ionic/core/components/ion-button.js";
import { defineCustomElement as defineButtons } from "@ionic/core/components/ion-buttons.js";
import { defineCustomElement as defineContent } from "@ionic/core/components/ion-content.js";
import { defineCustomElement as defineHeader } from "@ionic/core/components/ion-header.js";
import { defineCustomElement as definePopover } from "@ionic/core/components/ion-popover.js";
import { defineCustomElement as defineTitle } from "@ionic/core/components/ion-title.js";
import { defineCustomElement as defineToolbar } from "@ionic/core/components/ion-toolbar.js";
import { SyncIcons } from "@open-aviation-solutions/git-data-store-ui";
import { addIcons } from "ionicons";
import { defineCustomElement as defineIcon } from "ionicons/components/ion-icon.js";
import { alertCircle, cloudDoneOutline, cloudDownloadOutline, cloudOfflineOutline, cloudOutline, cloudUploadOutline, syncOutline } from "ionicons/icons";

import { MadeUpHost } from "../../tests/made-up-host.ts";

initialize();
addIcons({
  "alert-circle": alertCircle,
  "cloud-done-outline": cloudDoneOutline,
  "cloud-download-outline": cloudDownloadOutline,
  "cloud-offline-outline": cloudOfflineOutline,
  "cloud-outline": cloudOutline,
  "cloud-upload-outline": cloudUploadOutline,
  "sync-outline": syncOutline,
});
for (const define of [defineAlert, defineApp, defineButton, defineButtons, defineContent, defineHeader, defineIcon, definePopover, defineTitle, defineToolbar]) define();

// Whether a popover or a dialog is still opening or closing, for the tests to wait for, as a person would.
const moving = (by: number) => () => void (document.body.dataset.moving = String(Number(document.body.dataset.moving ?? 0) + by));
for (const kind of ["Popover", "Alert"])
  for (const [event, by] of [["WillPresent", 1], ["DidPresent", -1], ["WillDismiss", 1], ["DidDismiss", -1]] as const) document.addEventListener(`ion${kind}${event}`, moving(by));

const host = new MadeUpHost();
const icons = new SyncIcons(host, document.querySelectorAll<HTMLElement>("ion-toolbar"));
// For the tests to change what is here, as another window would.
Object.assign(window, { host, icons });
void icons.look();

// Invite page: the code is embedded in the form; signing in posts it. Opening
// the page spends nothing, so a link preview cannot burn the invite.
import { wirePairForm } from "./login.mjs";

wirePairForm(document.getElementById("invite-form"));

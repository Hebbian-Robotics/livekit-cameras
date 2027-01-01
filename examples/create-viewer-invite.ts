import { createInviteUrl } from "./invite.js";

console.log(await createInviteUrl("viewer"));
console.log(
  "Treat this viewer link as a secret: it grants access to the room's media.",
);

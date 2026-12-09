import init, { mount_mail_shell, mount_calendar, mount_people, mount_main_dialogs } from "./oo_ui_wasm.js";
init().then(() => {
  mount_mail_shell();
  mount_calendar();
  mount_people();
  mount_main_dialogs();
});

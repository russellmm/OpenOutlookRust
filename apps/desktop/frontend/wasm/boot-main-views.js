import init, { mount_calendar, mount_people, mount_main_dialogs } from "./oo_ui_wasm.js";
init().then(() => {
  mount_calendar();
  mount_people();
  mount_main_dialogs();
});

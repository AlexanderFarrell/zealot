import { getTabHistoryController } from '@websoil/engine';

/** Back through the app's own history: the desktop tab's, or the browser's on web and mobile. */
export function goBack(): void {
    const tabs = getTabHistoryController();
    if (tabs) tabs.goBack();
    else history.back();
}

/** Forward again, the counterpart of goBack. */
export function goForward(): void {
    const tabs = getTabHistoryController();
    if (tabs) tabs.goForward();
    else history.forward();
}

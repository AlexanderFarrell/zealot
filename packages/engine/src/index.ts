import * as api from './api/api_helper';
import * as commands from './ui/commands';
import * as hotkeys from './ui/hotkeys';
import { Events, ItemEvents } from './logic/events';
import { InitCSRFEndpoint, withCsrf, SetApiKey, SetClientLabel, get_json, get_blob, get_req, post_json,
    post_req, post_keepalive, patch_json, patch_req, put_req, post_req_form_data, delete_req, BasicAPI } from './api/api_helper';
import { BaseAPIElement, BaseElementEmpty, BaseElement } from './ui/base_element';
import { Popups } from './ui/popups';
import * as graphs from './ui/graphs';
import { Hotkey, CTRL_OR_META_KEY, ALT_KEY, SHIFT_KEY, CTRL_KEY } from './ui/hotkeys';
import { ModalCommands } from './ui/modal_commands';
import { NavigationCommands, setNavigator, getNavigator, registerNavigationCommands, setTabHistoryController, getTabHistoryController } from './ui/navigator';
import { ToolCommands, getToolHost, registerToolCommands, setToolHost } from './ui/tool_host';
import { setRightSidebarHost, getRightSidebarHost } from './ui/right_sidebar_host';
import { MobilePaneState } from './mobile_pane';
import { registerDropZone, unregisterDropZone, unregisterDropZonesIn } from './ui/drag_drop';
import { registerContextMenu, unregisterContextMenu, unregisterContextMenuIn, showContextMenu, attachContextMenus } from './ui/context_menu';
import { AppSettings } from './settings';
import { setDesktopMode, getDesktopMode, getRemoteHost } from './desktop_mode';
import { logInfo, logError } from './log';
import { ZoomCommands, ZOOM_STEPS, ZOOM_DEFAULT, getZoom, setZoom, zoomIn, zoomOut, resetZoom, canZoomIn, canZoomOut, onZoomChange, initZoom, registerZoomCommands } from './ui/zoom';
import { attach_hotkeys, isApplePlatform } from './ui/hotkeys';
import { setLinkOpeners, canOpenInNewTab, canOpenInNewWindow, openInNewTab, openInNewWindow, AppPaths, linkOpenActions, linkTarget, openFromEvent, bindLinkOpening, registerLink, openExternal, externalUrlFromHref, installExternalLinkHandler } from './ui/link_opening';

export {
    api,
    BaseAPIElement,
    BaseElementEmpty,
    BaseElement,
    Popups,
    commands,
    hotkeys,
    Hotkey,
    CTRL_OR_META_KEY,
    CTRL_KEY,
    ALT_KEY,
    SHIFT_KEY,
    InitCSRFEndpoint,
    withCsrf,
    SetApiKey,
    SetClientLabel,
    get_blob,
    get_json,
    get_req,
    post_json,
    post_req,
    post_keepalive,
    patch_json,
    patch_req,
    put_req,
    post_req_form_data,
    delete_req,
    BasicAPI,
    graphs,
    Events,
    ItemEvents,
    AppSettings,
    setDesktopMode,
    getDesktopMode,
    getRemoteHost,
    logInfo,
    logError,
    ModalCommands,
    NavigationCommands,
    setNavigator,
    getNavigator,
    registerNavigationCommands,
    setLinkOpeners,
    canOpenInNewTab,
    canOpenInNewWindow,
    openInNewTab,
    openInNewWindow,
    AppPaths,
    linkOpenActions,
    linkTarget,
    openFromEvent,
    bindLinkOpening,
    registerLink,
    openExternal,
    externalUrlFromHref,
    installExternalLinkHandler,
    setTabHistoryController,
    getTabHistoryController,
    ToolCommands,
    setToolHost,
    getToolHost,
    registerToolCommands,
    setRightSidebarHost,
    getRightSidebarHost,
    MobilePaneState,
    registerDropZone,
    unregisterDropZone,
    unregisterDropZonesIn,
    registerContextMenu,
    unregisterContextMenu,
    unregisterContextMenuIn,
    showContextMenu,
    attachContextMenus,
    ZoomCommands,
    ZOOM_STEPS,
    ZOOM_DEFAULT,
    getZoom,
    setZoom,
    zoomIn,
    zoomOut,
    resetZoom,
    canZoomIn,
    canZoomOut,
    onZoomChange,
    initZoom,
    registerZoomCommands,
    attach_hotkeys,
    isApplePlatform,
}

export type { DropZone } from './ui/drag_drop'
export { setDraggedTitleResolver, ITEM_ID_DRAG_TYPE, ITEM_TITLE_DRAG_TYPE } from './ui/drag_drop'
export type { ContextAction } from './ui/context_menu'

export { registerSettingsSection, getSettingsSections } from './ui/settings_sections';
export type { SettingsExtension } from './ui/settings_sections';
export type { Navigator, SettingsSection, PlannerView, TimeBlockView, AppLocation, LocationListener, TabHistoryController } from './ui/navigator'
export type { ToolHost, ToolShowOptions, ToolView } from './ui/tool_host'
export type { RightSidebarHost, SideViewMeta } from './ui/right_sidebar_host'
export { setActiveItem, clearActiveItem, getActiveItem, onActiveItemChange, ACTIVE_ITEM_TEXT_EVENT } from './ui/active_item'
export type { ActiveItem } from './ui/active_item'
export type { MobilePane, MobileSide } from './mobile_pane'
export { initFormFactor, getFormFactor, getLayout, isTouchLayout, decideFormFactor, decideLayout, LAYOUT_CHANGE_EVENT } from './form_factor'
export type { FormFactor, Layout, DeviceInfo } from './form_factor'
export type { Settings, ItemActionsMode, InterfaceSize, StartScreen, TabletNav, ReadableWidth } from './settings'
export type { DesktopMode } from './desktop_mode'
export type { LinkOpeners } from './ui/link_opening'
export type { PopupAction } from './ui/popups'

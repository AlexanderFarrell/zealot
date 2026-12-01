import { DateTime } from 'luxon';
import {
    BaseElement, ModalCommands, NavigationCommands, Popups, ToolCommands, commands,
    registerContextMenu, unregisterContextMenu,
    registerDropZone, unregisterDropZone,
    getNavigator, bindLinkOpening, linkOpenActions,
} from '@websoil/engine';
import type { ContextAction } from '@websoil/engine';
import { planDrop } from '../common/plan_drop';
import { icons } from '@zealot/content';


const todayIso    = () => DateTime.local().toISODate()!;
const thisWeekIso = () => DateTime.local().toFormat("kkkk-'W'WW");
const thisMonthIso = () => DateTime.local().toFormat('yyyy-MM');
const thisYearStr  = () => String(DateTime.local().year);

interface SideButtonInfo {
    Title: string;
    IconURL: string;
    Command?: string;
    On?: () => void;
    Url?: () => string;
    ContextActions?: () => ContextAction[];
    DropAction?: (itemId: number) => void;
}

type SideButtonEntry = SideButtonInfo | null;

class SideButton extends BaseElement<SideButtonInfo> {
    render() {
        this.innerHTML = `<img src="${this.data!.IconURL}">`;
        this.title = this.data!.Title;

        this.addEventListener('click', () => {
            if (this.data!.Command) {
                commands.runner.run(this.data!.Command!);
            } else if (this.data!.On) {
                this.data!.On();
            }
        });

        const info = this.data!;

        // Context menu
        unregisterContextMenu(this);
        if (info.Url) bindLinkOpening(this, () => info.Url!());
        if (info.Url || info.ContextActions) {
            // Built on open, so "today" is today even after midnight.
            registerContextMenu(this, () => {
                const baseActions = info.Url ? linkOpenActions(info.Url()) : [];
                const extras = info.ContextActions?.() ?? [];
                return baseActions.length > 0 && extras.length > 0
                    ? [...baseActions, { separator: true }, ...extras]
                    : [...baseActions, ...extras];
            });
        }

        // Drop zone
        unregisterDropZone(this);
        if (info.DropAction) {
            registerDropZone({
                element: this,
                onDragOver: () => this.classList.add('side-button--drop-target'),
                onDrop: (id) => {
                    this.classList.remove('side-button--drop-target');
                    info.DropAction!(id);
                },
                onDragLeave: () => this.classList.remove('side-button--drop-target'),
            });
        }
    }
}

export class SideButtons extends BaseElement<SideButtonEntry[]> {
    async render() {
        this.data!.forEach(entry => {
            if (entry != null) {
                this.appendChild(new SideButton().init(entry!));
            } else {
                this.appendChild(document.createElement('hr'));
            }
        });
    }
}

export function default_side_button_entries(): SideButtonEntry[] {
    const showNotImplemented = () => Popups.add_warning('This action is not implemented yet.');

    const buttons: SideButtonEntry[] = [
        {
            Title: "Home Page",
            IconURL: icons.home,
            Command: NavigationCommands.goHome,
            Url: () => '/',
        },
        {
            Title: "New Item",
            IconURL: icons.add,
            Command: ModalCommands.newItem,
        },
        {
            Title: "Random Items",
            IconURL: icons.chess,
            Command: ToolCommands.openRandom,
        },
        null,
        {
            Title: "Search",
            IconURL: icons.search,
            Command: ToolCommands.searchItems,
        },
        {
            Title: "Navigation Side View",
            IconURL: icons.tree2,
            Command: ToolCommands.openNavTree,
        },
        {
            Title: "Calendar",
            IconURL: icons.calendar,
            Command: ToolCommands.openCalendar,
        },
        null,
        {
            Title: "Daily Planner",
            IconURL: icons.today,
            Command: NavigationCommands.openDailyPlanner,
            Url: () => `/planner/daily/${todayIso()}`,
            ContextActions: () => [
                { label: "Yesterday", onClick: () => getNavigator().openPlanner('daily', DateTime.local().minus({ days: 1 }).toISODate()!) },
                { label: "Tomorrow",  onClick: () => getNavigator().openPlanner('daily', DateTime.local().plus({ days: 1 }).toISODate()!) },
            ],
            DropAction: (id) => { void planDrop(id, { Date: todayIso() }, `Date → ${DateTime.local().toFormat('ccc d LLL')}`); },
        },
        {
            Title: "Weekly Planner",
            IconURL: icons.week,
            Command: NavigationCommands.openWeeklyPlanner,
            Url: () => `/planner/weekly/${thisWeekIso()}`,
            ContextActions: () => [
                { label: "Last Week", onClick: () => getNavigator().openPlanner('weekly', DateTime.local().minus({ weeks: 1 }).toFormat("kkkk-'W'WW")) },
                { label: "Next Week", onClick: () => getNavigator().openPlanner('weekly', DateTime.local().plus({ weeks: 1 }).toFormat("kkkk-'W'WW")) },
            ],
            DropAction: (id) => { void planDrop(id, { Week: thisWeekIso() }, `Week → ${thisWeekIso()}`); },
        },
        {
            Title: "Monthly Planner",
            IconURL: icons.moon,
            Command: NavigationCommands.openMonthlyPlanner,
            Url: () => `/planner/monthly/${thisMonthIso()}`,
            ContextActions: () => [
                { label: "Last Month", onClick: () => getNavigator().openPlanner('monthly', DateTime.local().minus({ months: 1 }).toFormat('yyyy-MM')) },
                { label: "Next Month", onClick: () => getNavigator().openPlanner('monthly', DateTime.local().plus({ months: 1 }).toFormat('yyyy-MM')) },
            ],
            DropAction: (id) => {
                const now = DateTime.local();
                void planDrop(id, { Month: now.month, Year: now.year }, `Month → ${now.toFormat('LLLL yyyy')}`);
            },
        },
        {
            Title: "Annual Planner",
            IconURL: icons.sun,
            Command: NavigationCommands.openAnnualPlanner,
            Url: () => `/planner/annual/${thisYearStr()}`,
            ContextActions: () => [
                { label: "Last Year", onClick: () => getNavigator().openPlanner('annual', String(DateTime.local().year - 1)) },
                { label: "Next Year", onClick: () => getNavigator().openPlanner('annual', String(DateTime.local().year + 1)) },
            ],
            DropAction: (id) => { void planDrop(id, { Year: DateTime.local().year }, `Year → ${DateTime.local().year}`); },
        },
        null,
        {
            Title: "Types",
            IconURL: icons.table,
            Command: NavigationCommands.openTypes,
            Url: () => '/types',
        },
        {
            Title: "Analysis",
            IconURL: icons.science,
            Command: NavigationCommands.openAnalysis,
            Url: () => '/analysis',
            ContextActions: () => [
                { label: "Specify",     onClick: () => getNavigator().openAnalysisSpecify() },
                { label: "Working",     onClick: () => getNavigator().openAnalysisWorking() },
                { label: "Recent",      onClick: () => getNavigator().openAnalysisRecent() },
                { label: "Backlog",     onClick: () => getNavigator().openAnalysisBacklog() },
                { label: "Overdue",     onClick: () => getNavigator().openAnalysisOverdue() },
                { label: "Most Viewed", onClick: () => getNavigator().openAnalysisMostViewed() },
            ],
        },
        {
            Title: "Rules",
            IconURL: icons.rules,
            Command: NavigationCommands.openRules,
            Url: () => '/rules',
        },
        {
            Title: "Media",
            IconURL: icons.items,
            Command: NavigationCommands.openMedia,
            Url: () => '/media',
        },
        {
            Title: "Settings",
            IconURL: icons.settings,
            Command: NavigationCommands.openSettings,
            Url: () => '/settings/attributes',
            ContextActions: () => [
                { label: "Attributes", onClick: () => getNavigator().openSettings('attributes') },
                { label: "Types",      onClick: () => getNavigator().openSettings('types') },
                { label: "Planner",    onClick: () => getNavigator().openSettings('planner') },
                { label: "Wiki",       onClick: () => getNavigator().openSettings('wiki') },
                { label: "Data",       onClick: () => getNavigator().openSettings('data') },
                { label: "User",       onClick: () => getNavigator().openSettings('user') },
            ],
        },
        {
            Title: "Logout",
            IconURL: icons.logout,
            On: showNotImplemented,
        },
    ];

    return buttons;
}

customElements.define('side-buttons', SideButtons);
customElements.define('side-button', SideButton);

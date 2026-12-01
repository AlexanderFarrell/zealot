import BaseElement from "./base_element";

export type ErrorType = "error" | "warning" | "note";

/** A button on a popup, such as Undo (Z288). */
export interface PopupAction {
	label: string,
	onClick: () => void,
}

interface PopupInfo {
	kind: ErrorType,
	text: string,
	time_to_live: number,
	action?: PopupAction,
}

class Popup extends BaseElement<PopupInfo> {
	render() {
		const text = document.createElement('span');
		text.className = 'popup-text';
		text.innerText = this.data!.text;
		this.replaceChildren(text);
		this.classList.add(this.data!.kind);
		const action = this.data!.action;
		if (action) {
			const button = document.createElement('button');
			button.type = 'button';
			button.className = 'popup-action';
			button.textContent = action.label;
			button.addEventListener('click', () => {
				action.onClick();
				this.remove();
			});
			this.append(button);
		}

		setTimeout(() => {
			this.remove();
		}, this.data!.time_to_live * 1000);
	}
}

export class Popups {
	private static container: HTMLDivElement | null = null;

	private static init() {
		// Create element
		Popups.container = document.createElement('div');
		Popups.container!.id = "popup_container";
		document.body.appendChild(Popups.container!);
	}

	static add(text: string, kind: ErrorType = "note", time_to_live: number = 5, action?: PopupAction) {
		// Lazy init
		if (!Popups.container) {
			Popups.init()
		}

		Popups.container?.appendChild(new Popup().init({
			kind,
			text,
			time_to_live,
			...(action ? { action } : {}),
		}))
	}

	static add_error(text: string) {
		Popups.add(text, 'error', 10);
	}

	static add_warning(text: string) {
		Popups.add(text, 'warning', 10);
	}
}

customElements.define('popup-', Popup);

export default Popups;
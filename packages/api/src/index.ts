import { AttributeAPI } from "./attribute";
import { AuthAPI } from "./auth";
import { BaseAPI } from "./common";
import { AttributeKindAPI } from './attribute_kind';
import { ItemAPI } from "./item";
import { ItemTypeAPI } from "./item_type";
import { CommentAPI } from "./comment";
import { DevicesAPI } from "./devices";
import { HistoryAPI } from "./history";
import { SyncAPI } from "./sync";
import { MediaAPI } from "./media";
import { PlannerAPI } from "./planner";
import { RepeatAPI } from "./repeat";
import { RuleAPI } from "./rule";
import { StatisticAPI } from "./statistic";
import { ViewAPI } from "./view";

class ZealotAPI extends BaseAPI {
    public Auth: AuthAPI;
    public Attribute: AttributeAPI;
    public AttributeKind: AttributeKindAPI;
    public Item: ItemAPI;
    public ItemType: ItemTypeAPI;
    public Comment: CommentAPI;
    public Devices: DevicesAPI;
    public History: HistoryAPI;
    public Sync: SyncAPI;
    public Media: MediaAPI;
    public Planner: PlannerAPI;
    public Repeat: RepeatAPI;
    public Rule: RuleAPI;
    public Statistic: StatisticAPI;
    public View: ViewAPI;

    public constructor(baseUrl: string) {
        super(baseUrl)
        this.Auth = new AuthAPI(baseUrl);
        this.Attribute = new AttributeAPI(baseUrl);
        this.AttributeKind = new AttributeKindAPI(baseUrl);
        this.Comment = new CommentAPI(baseUrl);
        this.Devices = new DevicesAPI(baseUrl);
        this.History = new HistoryAPI(baseUrl);
        this.Sync = new SyncAPI(baseUrl);
        this.Item = new ItemAPI(baseUrl);
        this.ItemType = new ItemTypeAPI(baseUrl);
        this.Media = new MediaAPI(baseUrl);
        this.Planner = new PlannerAPI(baseUrl);
        this.Repeat = new RepeatAPI(baseUrl);
        this.Rule = new RuleAPI(baseUrl);
        this.Statistic = new StatisticAPI(baseUrl);
        this.View = new ViewAPI(baseUrl);
    }
}

export default ZealotAPI;

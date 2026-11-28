use std::sync::Arc;

use crate::{
    change_set::ChangeSets,
    ports::{ZealotPorts, events::EventPort},
    repos::ZealotRepos,
    services::{
        account::AccountService, analysis::AnalysisService, attribute::AttributeService,
        auth::AuthService, comment::CommentService, history::HistoryService, item::ItemService,
        item_type::{ItemTypeService, KindDefaults}, media::MediaService, planner::PlannerService, repeat::RepeatService, rule::RuleService,
        statistic::StatisticService, sync::SyncService, time_block::TimeBlockService, view::ViewService,
    },
};

pub mod account;
pub mod analysis;
pub mod attribute;
pub mod auth;
pub mod comment;
pub mod common;
pub mod history;
pub mod item;
pub mod item_type;
pub mod media;
pub mod meta;
pub mod planner;
pub mod repeat;
pub mod rule;
pub mod scope;
pub mod statistic;
pub mod sync;
pub mod sync_schedule;
pub mod time_block;
pub mod view;

#[derive(Debug, Clone)]
pub struct ZealotServices {
    pub account: Arc<AccountService>,
    pub analysis: Arc<AnalysisService>,
    pub attribute: Arc<AttributeService>,
    pub auth: Arc<AuthService>,
    pub comment: Arc<CommentService>,
    pub history: Arc<HistoryService>,
    pub item: Arc<ItemService>,
    pub item_type: Arc<ItemTypeService>,
    pub media: Arc<MediaService>,
    pub planner: Arc<PlannerService>,
    pub repeat: Arc<RepeatService>,
    pub rule: Arc<RuleService>,
    pub statistic: Arc<StatisticService>,
    pub sync: Arc<SyncService>,
    pub time_block: Arc<TimeBlockService>,
    pub view: Arc<ViewService>,
    pub change_sets: Arc<ChangeSets>,

    pub ports: ZealotPorts,
    pub repos: ZealotRepos,
}

impl ZealotServices {
    pub fn new(ports: ZealotPorts, repos: ZealotRepos) -> Self {
        let change_sets = Arc::new(ChangeSets::new(&repos.revision, &ports.events));
        let events: Arc<dyn EventPort> = change_sets.event_port();
        let item = Arc::new(ItemService::new(
            &repos.item,
            &repos.item_attribute_value,
            &repos.item_external_link,
            &repos.item_heading,
            &repos.item_link,
            &repos.item_type,
            &repos.attribute,
            &events,
        )
        .with_change_sets(&change_sets));
        let comment = Arc::new(CommentService::new(&repos.comment, &item, &events));
        let planner = Arc::new(PlannerService::new(&item));
        let repeat = Arc::new(RepeatService::new(&repos.repeat, &item));
        let rule = Arc::new(
            RuleService::new(&repos.rule, &ports.rule_runner).with_change_sets(&change_sets),
        );
        let statistic = Arc::new(StatisticService::new(&repos.statistic, &item));
        let time_block = Arc::new(TimeBlockService::new(&Arc::clone(&repos.time_block), &item));

        let view = Arc::new(ViewService::new(&item));
        let history = Arc::new(HistoryService::new(
            &repos.revision,
            &repos.scope,
            &repos.account,
            &item,
            &change_sets,
        ));

        let sync = Arc::new(SyncService::new(&repos.sync).with_sync(
            &repos.revision,
            &repos.scope,
            &repos.account,
            &item,
            &change_sets,
        )
        .with_media(&ports.media));
        let media = Arc::new(MediaService::new(&ports.media).with_manifest(&sync));

        Self {
            account: Arc::new(AccountService::new(&repos.account)),
            analysis: Arc::new(AnalysisService::new(&repos.item, &repos.item_view)),
            attribute: Arc::new(
                AttributeService::new(&repos.attribute).with_change_sets(&change_sets),
            ),
            auth: Arc::new(AuthService::new(
                &repos.account,
                &ports.password,
                &repos.session,
            )),
            comment,
            history,
            item,
            item_type: Arc::new(
                ItemTypeService::new(&repos.item_type)
                    .with_defaults(Arc::new(KindDefaults::new(&repos.attribute)))
                    .with_change_sets(&change_sets),
            ),
            media,
            planner,
            repeat,
            rule,
            statistic,
            sync,
            time_block,
            view,
            change_sets,
            repos,
            ports,
        }
    }
}

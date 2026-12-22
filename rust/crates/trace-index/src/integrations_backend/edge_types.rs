// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Framework ids and the edge types each integration declares in
//! `registerSchema()` (ported verbatim from the TS plugins).

use crate::integrations_backend::model::EdgeDeclaration;

/// Backend web/ORM framework integrations ported in WP-E3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FrameworkId {
    Laravel,
    Spring,
    Django,
    Flask,
    FastApi,
    SqlAlchemy,
    Rails,
    Gin,
    Echo,
}

impl FrameworkId {
    pub fn name(&self) -> &'static str {
        match self {
            FrameworkId::Laravel => "laravel",
            FrameworkId::Spring => "spring",
            FrameworkId::Django => "django",
            FrameworkId::Flask => "flask",
            FrameworkId::FastApi => "fastapi",
            FrameworkId::SqlAlchemy => "sqlalchemy",
            FrameworkId::Rails => "rails",
            FrameworkId::Gin => "gin",
            FrameworkId::Echo => "echo",
        }
    }

    /// Execution order approximating the TS plugin registry's priority ordering
    /// (Laravel 0, Python frameworks 10, Gin/Echo 25, Spring/Rails 50).
    pub fn priority(&self) -> u32 {
        match self {
            FrameworkId::Laravel => 0,
            FrameworkId::Django
            | FrameworkId::Flask
            | FrameworkId::FastApi
            | FrameworkId::SqlAlchemy => 10,
            FrameworkId::Gin | FrameworkId::Echo => 25,
            FrameworkId::Spring | FrameworkId::Rails => 50,
        }
    }

    /// Language value (`files.language`) this framework's plugins parse.
    pub fn language(&self) -> &'static str {
        match self {
            FrameworkId::Laravel => "php",
            FrameworkId::Spring => "java",
            FrameworkId::Django
            | FrameworkId::Flask
            | FrameworkId::FastApi
            | FrameworkId::SqlAlchemy => "python",
            FrameworkId::Rails => "ruby",
            FrameworkId::Gin | FrameworkId::Echo => "go",
        }
    }

    pub fn all() -> &'static [FrameworkId] {
        &[
            FrameworkId::Laravel,
            FrameworkId::Spring,
            FrameworkId::Django,
            FrameworkId::Flask,
            FrameworkId::FastApi,
            FrameworkId::SqlAlchemy,
            FrameworkId::Rails,
            FrameworkId::Gin,
            FrameworkId::Echo,
        ]
    }

    pub fn from_name(name: &str) -> Option<Self> {
        FrameworkId::all()
            .iter()
            .copied()
            .find(|f| f.name() == name.to_ascii_lowercase())
    }

    pub fn edge_declarations(&self) -> &'static [EdgeDeclaration] {
        match self {
            FrameworkId::Laravel => LARAVEL_EDGE_TYPES,
            FrameworkId::Spring => SPRING_EDGE_TYPES,
            FrameworkId::Django => DJANGO_EDGE_TYPES,
            FrameworkId::Flask => FLASK_EDGE_TYPES,
            FrameworkId::FastApi => FASTAPI_EDGE_TYPES,
            FrameworkId::SqlAlchemy => SQLALCHEMY_EDGE_TYPES,
            FrameworkId::Rails => RAILS_EDGE_TYPES,
            FrameworkId::Gin => GIN_EDGE_TYPES,
            FrameworkId::Echo => ECHO_EDGE_TYPES,
        }
    }
}

/// 49 declared Laravel edge types (includes ecosystem packages; core only emits
/// a subset, documented in the TS porting spec).
pub const LARAVEL_EDGE_TYPES: &[EdgeDeclaration] = &[
    EdgeDeclaration {
        name: "routes_to",
        category: "laravel",
        description: "Route -> Controller",
    },
    EdgeDeclaration {
        name: "has_many",
        category: "laravel",
        description: "Eloquent hasMany",
    },
    EdgeDeclaration {
        name: "belongs_to",
        category: "laravel",
        description: "Eloquent belongsTo",
    },
    EdgeDeclaration {
        name: "belongs_to_many",
        category: "laravel",
        description: "Eloquent belongsToMany",
    },
    EdgeDeclaration {
        name: "has_one",
        category: "laravel",
        description: "Eloquent hasOne",
    },
    EdgeDeclaration {
        name: "morphs_to",
        category: "laravel",
        description: "Eloquent morphTo",
    },
    EdgeDeclaration {
        name: "validates_with",
        category: "laravel",
        description: "Controller -> FormRequest",
    },
    EdgeDeclaration {
        name: "dispatches",
        category: "laravel",
        description: "Dispatches event/job",
    },
    EdgeDeclaration {
        name: "listens_to",
        category: "laravel",
        description: "Listener -> Event",
    },
    EdgeDeclaration {
        name: "middleware_guards",
        category: "laravel",
        description: "Route -> Middleware",
    },
    EdgeDeclaration {
        name: "migrates",
        category: "laravel",
        description: "Migration -> table",
    },
    EdgeDeclaration {
        name: "nova_resource_for",
        category: "nova",
        description: "Nova Resource → Eloquent Model",
    },
    EdgeDeclaration {
        name: "nova_field_relationship",
        category: "nova",
        description: "Nova Resource → related Nova Resource via field",
    },
    EdgeDeclaration {
        name: "nova_action_on",
        category: "nova",
        description: "Action → Resource",
    },
    EdgeDeclaration {
        name: "nova_filter_on",
        category: "nova",
        description: "Filter → Resource",
    },
    EdgeDeclaration {
        name: "nova_lens_on",
        category: "nova",
        description: "Lens → Resource",
    },
    EdgeDeclaration {
        name: "nova_metric_queries",
        category: "nova",
        description: "Metric → Eloquent Model",
    },
    EdgeDeclaration {
        name: "filament_resource_for",
        category: "filament",
        description: "Resource → Eloquent Model",
    },
    EdgeDeclaration {
        name: "filament_relation_manager",
        category: "filament",
        description: "Resource → RelationManager",
    },
    EdgeDeclaration {
        name: "filament_form_relationship",
        category: "filament",
        description: "Form field →relationship() → Model",
    },
    EdgeDeclaration {
        name: "filament_page_for",
        category: "filament",
        description: "Page registered on Resource",
    },
    EdgeDeclaration {
        name: "filament_panel_registers",
        category: "filament",
        description: "PanelProvider → Resource/Page/Widget",
    },
    EdgeDeclaration {
        name: "filament_widget_queries",
        category: "filament",
        description: "Widget → Eloquent Model",
    },
    EdgeDeclaration {
        name: "livewire_renders",
        category: "livewire",
        description: "Component class → Blade view",
    },
    EdgeDeclaration {
        name: "livewire_dispatches",
        category: "livewire",
        description: "Component dispatches event",
    },
    EdgeDeclaration {
        name: "livewire_listens",
        category: "livewire",
        description: "Component listens for event",
    },
    EdgeDeclaration {
        name: "livewire_child_of",
        category: "livewire",
        description: "Blade <livewire:child/> → Component",
    },
    EdgeDeclaration {
        name: "livewire_uses_model",
        category: "livewire",
        description: "Component → Eloquent Model",
    },
    EdgeDeclaration {
        name: "livewire_form",
        category: "livewire",
        description: "Component → Form class (v3)",
    },
    EdgeDeclaration {
        name: "livewire_action",
        category: "livewire",
        description: "wire:click → Component method",
    },
    EdgeDeclaration {
        name: "feature_defined_in",
        category: "pennant",
        description: "Feature flag defined via Feature::define()",
    },
    EdgeDeclaration {
        name: "feature_checked_by",
        category: "pennant",
        description: "Feature flag checked in PHP/Blade",
    },
    EdgeDeclaration {
        name: "feature_gates_route",
        category: "pennant",
        description: "Route protected by features middleware",
    },
    EdgeDeclaration {
        name: "broadcasts_on",
        category: "broadcasting",
        description: "Event broadcasts on a channel",
    },
    EdgeDeclaration {
        name: "channel_authorized_by",
        category: "broadcasting",
        description: "Channel authorization callback or class",
    },
    EdgeDeclaration {
        name: "broadcast_as",
        category: "broadcasting",
        description: "Event broadcast name override",
    },
    EdgeDeclaration {
        name: "data_nests",
        category: "laravel-data",
        description: "Data class property references another Data class",
    },
    EdgeDeclaration {
        name: "data_collects",
        category: "laravel-data",
        description: "DataCollection<T> references a Data class",
    },
    EdgeDeclaration {
        name: "data_maps_from",
        category: "laravel-data",
        description: "Data class maps from an Eloquent model",
    },
    EdgeDeclaration {
        name: "horizon_job_on_queue",
        category: "horizon",
        description: "Job dispatched to a specific queue",
    },
    EdgeDeclaration {
        name: "horizon_job_connection",
        category: "horizon",
        description: "Job uses a specific queue connection",
    },
    EdgeDeclaration {
        name: "horizon_supervises_queue",
        category: "horizon",
        description: "Horizon supervisor manages a queue",
    },
    EdgeDeclaration {
        name: "cashier_billable",
        category: "cashier",
        description: "Model uses Billable trait (Stripe integration)",
    },
    EdgeDeclaration {
        name: "cashier_subscription",
        category: "cashier",
        description: "Model uses subscription method",
    },
    EdgeDeclaration {
        name: "cashier_webhook",
        category: "cashier",
        description: "Route handles Cashier/Stripe webhook",
    },
    EdgeDeclaration {
        name: "scout_searchable",
        category: "scout",
        description: "Model uses Searchable trait (full-text search index)",
    },
    EdgeDeclaration {
        name: "socialite_uses_provider",
        category: "socialite",
        description: "Controller uses Socialite OAuth provider",
    },
    EdgeDeclaration {
        name: "socialite_custom_provider",
        category: "socialite",
        description: "Custom Socialite OAuth provider class",
    },
    EdgeDeclaration {
        name: "medialibrary_collection",
        category: "medialibrary",
        description: "Model declares a spatie media collection",
    },
];

pub const SPRING_EDGE_TYPES: &[EdgeDeclaration] = &[
    EdgeDeclaration {
        name: "spring_route",
        category: "http",
        description: "Spring MVC/REST route mapping",
    },
    EdgeDeclaration {
        name: "spring_injects",
        category: "di",
        description: "Spring dependency injection",
    },
    EdgeDeclaration {
        name: "spring_entity_relation",
        category: "orm",
        description: "JPA entity relationship",
    },
    EdgeDeclaration {
        name: "spring_component_scan",
        category: "framework",
        description: "Component scan scope",
    },
    EdgeDeclaration {
        name: "spring_config_value",
        category: "config",
        description: "@Value injection",
    },
];

/// 7 declared edge types + the 4 dynamic relation edge types. Registering the
/// four `django_*` relation names is a deliberate Rust fix for spec finding F5
/// (TS Pass 2 emitted them without declaring them, so `storeRawEdges` dropped
/// them as unknown edge types).
pub const DJANGO_EDGE_TYPES: &[EdgeDeclaration] = &[
    EdgeDeclaration {
        name: "django_url_routes_to",
        category: "django",
        description: "URL pattern routes to view",
    },
    EdgeDeclaration {
        name: "django_includes_urls",
        category: "django",
        description: "URL config includes another URL module",
    },
    EdgeDeclaration {
        name: "django_view_uses_model",
        category: "django",
        description: "View references a model",
    },
    EdgeDeclaration {
        name: "django_view_template",
        category: "django",
        description: "View renders a template",
    },
    EdgeDeclaration {
        name: "django_signal_receiver",
        category: "django",
        description: "Signal receiver connected to signal+sender",
    },
    EdgeDeclaration {
        name: "django_admin_registers",
        category: "django",
        description: "Admin class registers a model",
    },
    EdgeDeclaration {
        name: "django_form_meta_model",
        category: "django",
        description: "ModelForm Meta.model reference",
    },
    EdgeDeclaration {
        name: "django_foreign_key",
        category: "django",
        description: "Django ForeignKey relation (Rust F5 fix: registered)",
    },
    EdgeDeclaration {
        name: "django_many_to_many",
        category: "django",
        description: "Django ManyToManyField relation (Rust F5 fix: registered)",
    },
    EdgeDeclaration {
        name: "django_one_to_one",
        category: "django",
        description: "Django OneToOneField relation (Rust F5 fix: registered)",
    },
    EdgeDeclaration {
        name: "django_generic_foreign_key",
        category: "django",
        description: "Django GenericForeignKey relation (Rust F5 fix: registered)",
    },
];

pub const FLASK_EDGE_TYPES: &[EdgeDeclaration] = &[
    EdgeDeclaration {
        name: "flask_route",
        category: "flask",
        description: "Flask route decorator → handler function",
    },
    EdgeDeclaration {
        name: "flask_blueprint_mounts",
        category: "flask",
        description: "app.register_blueprint() mount",
    },
    EdgeDeclaration {
        name: "flask_before_request",
        category: "flask",
        description: "@app.before_request hook",
    },
    EdgeDeclaration {
        name: "flask_error_handler",
        category: "flask",
        description: "@app.errorhandler() registration",
    },
];

pub const FASTAPI_EDGE_TYPES: &[EdgeDeclaration] = &[
    EdgeDeclaration {
        name: "fastapi_route",
        category: "fastapi",
        description: "FastAPI route decorator → handler function",
    },
    EdgeDeclaration {
        name: "fastapi_depends",
        category: "fastapi",
        description: "FastAPI Depends() dependency injection",
    },
    EdgeDeclaration {
        name: "fastapi_request_model",
        category: "fastapi",
        description: "Route handler → Pydantic request model",
    },
    EdgeDeclaration {
        name: "fastapi_response_model",
        category: "fastapi",
        description: "Route decorator → Pydantic response model",
    },
    EdgeDeclaration {
        name: "fastapi_router_mounts",
        category: "fastapi",
        description: "app.include_router() mount",
    },
];

pub const SQLALCHEMY_EDGE_TYPES: &[EdgeDeclaration] = &[
    EdgeDeclaration {
        name: "sqla_relationship",
        category: "sqlalchemy",
        description: "SQLAlchemy relationship() between models",
    },
    EdgeDeclaration {
        name: "sqla_fk",
        category: "sqlalchemy",
        description: "SQLAlchemy ForeignKey constraint",
    },
    EdgeDeclaration {
        name: "sqla_migrates",
        category: "sqlalchemy",
        description: "Alembic migration operation on a table",
    },
];

pub const RAILS_EDGE_TYPES: &[EdgeDeclaration] = &[
    EdgeDeclaration {
        name: "rails_route",
        category: "http",
        description: "Rails route mapping",
    },
    EdgeDeclaration {
        name: "rails_has_many",
        category: "orm",
        description: "ActiveRecord has_many",
    },
    EdgeDeclaration {
        name: "rails_belongs_to",
        category: "orm",
        description: "ActiveRecord belongs_to",
    },
    EdgeDeclaration {
        name: "rails_has_one",
        category: "orm",
        description: "ActiveRecord has_one",
    },
    EdgeDeclaration {
        name: "rails_habtm",
        category: "orm",
        description: "ActiveRecord has_and_belongs_to_many",
    },
    EdgeDeclaration {
        name: "rails_before_action",
        category: "middleware",
        description: "Controller before_action callback",
    },
    EdgeDeclaration {
        name: "rails_validates",
        category: "validation",
        description: "Model validation",
    },
];

pub const GIN_EDGE_TYPES: &[EdgeDeclaration] = &[
    EdgeDeclaration {
        name: "gin_route",
        category: "gin",
        description: "Gin route handler",
    },
    EdgeDeclaration {
        name: "gin_middleware",
        category: "gin",
        description: "Gin middleware usage",
    },
    EdgeDeclaration {
        name: "gin_group",
        category: "gin",
        description: "Gin route group",
    },
];

pub const ECHO_EDGE_TYPES: &[EdgeDeclaration] = &[
    EdgeDeclaration {
        name: "echo_route",
        category: "echo",
        description: "Echo route handler",
    },
    EdgeDeclaration {
        name: "echo_middleware",
        category: "echo",
        description: "Echo middleware usage",
    },
    EdgeDeclaration {
        name: "echo_group",
        category: "echo",
        description: "Echo route group",
    },
];

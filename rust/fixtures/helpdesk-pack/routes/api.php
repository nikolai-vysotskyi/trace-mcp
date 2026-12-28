<?php

use App\Http\Controllers\Support\TicketController;
use Illuminate\Support\Facades\Route;

Route::middleware('auth:sanctum')->prefix('my')->group(function () {
    Route::get('/tickets', [TicketController::class, 'index'])->name('my.tickets');
    Route::get('/tickets/unread-count', [TicketController::class, 'unreadCount'])->name('my.tickets.unread');
    Route::get('/tickets/{ticket}/messages', [TicketController::class, 'messages'])->name('my.tickets.messages');
    Route::post('/tickets/{ticket}/messages', [TicketController::class, 'sendMessage'])->name('my.tickets.messages.send');
    Route::post('/queues/{shortHash}/ticket', [TicketController::class, 'createTicket'])->name('my.queues.ticket.create');
    Route::post('/queues/{shortHash}/message', [TicketController::class, 'createTicketWithMessage'])->name('my.queues.message.create');
    Route::get('/threads', [TicketController::class, 'myThreads'])->name('my.threads');
    Route::get('/threads/unread-count', [TicketController::class, 'myThreadsUnreadCount'])->name('my.threads.unread');
    Route::get('/threads/{ticket}/messages', [TicketController::class, 'myThreadMessages'])->name('my.threads.messages');
    Route::post('/threads/{ticket}/messages', [TicketController::class, 'sendMessageToAgent'])->name('my.threads.messages.send');
});

Route::middleware('auth:sanctum')->prefix('workspace')->group(function () {
    Route::prefix('settings')->group(function () {
        Route::get('/settings/index', [App\Http\Controllers\Settings\SettingsController::class, 'index'])->name('settings.index');
        Route::get('/settings/show', [App\Http\Controllers\Settings\SettingsController::class, 'show'])->name('settings.show');
        Route::post('/settings/store', [App\Http\Controllers\Settings\SettingsController::class, 'store'])->name('settings.store');
        Route::put('/settings/update', [App\Http\Controllers\Settings\SettingsController::class, 'update'])->name('settings.update');
        Route::delete('/settings/destroy', [App\Http\Controllers\Settings\SettingsController::class, 'destroy'])->name('settings.destroy');
        Route::post('/settings/restore', [App\Http\Controllers\Settings\SettingsController::class, 'restore'])->name('settings.restore');
        Route::get('/settings/history', [App\Http\Controllers\Settings\SettingsController::class, 'history'])->name('settings.history');
    });
    Route::prefix('catalog')->group(function () {
        Route::get('/catalog/index', [App\Http\Controllers\Catalog\CatalogController::class, 'index'])->name('catalog.index');
        Route::get('/catalog/show', [App\Http\Controllers\Catalog\CatalogController::class, 'show'])->name('catalog.show');
        Route::post('/catalog/store', [App\Http\Controllers\Catalog\CatalogController::class, 'store'])->name('catalog.store');
        Route::put('/catalog/update', [App\Http\Controllers\Catalog\CatalogController::class, 'update'])->name('catalog.update');
        Route::delete('/catalog/destroy', [App\Http\Controllers\Catalog\CatalogController::class, 'destroy'])->name('catalog.destroy');
        Route::post('/catalog/restore', [App\Http\Controllers\Catalog\CatalogController::class, 'restore'])->name('catalog.restore');
        Route::get('/catalog/history', [App\Http\Controllers\Catalog\CatalogController::class, 'history'])->name('catalog.history');
    });
    Route::prefix('billing')->group(function () {
        Route::get('/billing/index', [App\Http\Controllers\Billing\BillingController::class, 'index'])->name('billing.index');
        Route::get('/billing/show', [App\Http\Controllers\Billing\BillingController::class, 'show'])->name('billing.show');
        Route::post('/billing/store', [App\Http\Controllers\Billing\BillingController::class, 'store'])->name('billing.store');
        Route::put('/billing/update', [App\Http\Controllers\Billing\BillingController::class, 'update'])->name('billing.update');
        Route::delete('/billing/destroy', [App\Http\Controllers\Billing\BillingController::class, 'destroy'])->name('billing.destroy');
        Route::post('/billing/restore', [App\Http\Controllers\Billing\BillingController::class, 'restore'])->name('billing.restore');
        Route::get('/billing/history', [App\Http\Controllers\Billing\BillingController::class, 'history'])->name('billing.history');
    });
    Route::prefix('reports')->group(function () {
        Route::get('/reports/index', [App\Http\Controllers\Reports\ReportsController::class, 'index'])->name('reports.index');
        Route::get('/reports/show', [App\Http\Controllers\Reports\ReportsController::class, 'show'])->name('reports.show');
        Route::post('/reports/store', [App\Http\Controllers\Reports\ReportsController::class, 'store'])->name('reports.store');
        Route::put('/reports/update', [App\Http\Controllers\Reports\ReportsController::class, 'update'])->name('reports.update');
        Route::delete('/reports/destroy', [App\Http\Controllers\Reports\ReportsController::class, 'destroy'])->name('reports.destroy');
        Route::post('/reports/restore', [App\Http\Controllers\Reports\ReportsController::class, 'restore'])->name('reports.restore');
        Route::get('/reports/history', [App\Http\Controllers\Reports\ReportsController::class, 'history'])->name('reports.history');
    });
    Route::prefix('media')->group(function () {
        Route::get('/media/index', [App\Http\Controllers\Media\MediaController::class, 'index'])->name('media.index');
        Route::get('/media/show', [App\Http\Controllers\Media\MediaController::class, 'show'])->name('media.show');
        Route::post('/media/store', [App\Http\Controllers\Media\MediaController::class, 'store'])->name('media.store');
        Route::put('/media/update', [App\Http\Controllers\Media\MediaController::class, 'update'])->name('media.update');
        Route::delete('/media/destroy', [App\Http\Controllers\Media\MediaController::class, 'destroy'])->name('media.destroy');
        Route::post('/media/restore', [App\Http\Controllers\Media\MediaController::class, 'restore'])->name('media.restore');
        Route::get('/media/history', [App\Http\Controllers\Media\MediaController::class, 'history'])->name('media.history');
    });
    Route::prefix('teams')->group(function () {
        Route::get('/teams/index', [App\Http\Controllers\Teams\TeamsController::class, 'index'])->name('teams.index');
        Route::get('/teams/show', [App\Http\Controllers\Teams\TeamsController::class, 'show'])->name('teams.show');
        Route::post('/teams/store', [App\Http\Controllers\Teams\TeamsController::class, 'store'])->name('teams.store');
        Route::put('/teams/update', [App\Http\Controllers\Teams\TeamsController::class, 'update'])->name('teams.update');
        Route::delete('/teams/destroy', [App\Http\Controllers\Teams\TeamsController::class, 'destroy'])->name('teams.destroy');
        Route::post('/teams/restore', [App\Http\Controllers\Teams\TeamsController::class, 'restore'])->name('teams.restore');
        Route::get('/teams/history', [App\Http\Controllers\Teams\TeamsController::class, 'history'])->name('teams.history');
    });
    Route::prefix('audit')->group(function () {
        Route::get('/audit/index', [App\Http\Controllers\Audit\AuditController::class, 'index'])->name('audit.index');
        Route::get('/audit/show', [App\Http\Controllers\Audit\AuditController::class, 'show'])->name('audit.show');
        Route::post('/audit/store', [App\Http\Controllers\Audit\AuditController::class, 'store'])->name('audit.store');
        Route::put('/audit/update', [App\Http\Controllers\Audit\AuditController::class, 'update'])->name('audit.update');
        Route::delete('/audit/destroy', [App\Http\Controllers\Audit\AuditController::class, 'destroy'])->name('audit.destroy');
        Route::post('/audit/restore', [App\Http\Controllers\Audit\AuditController::class, 'restore'])->name('audit.restore');
        Route::get('/audit/history', [App\Http\Controllers\Audit\AuditController::class, 'history'])->name('audit.history');
    });
    Route::prefix('exports')->group(function () {
        Route::get('/exports/index', [App\Http\Controllers\Exports\ExportsController::class, 'index'])->name('exports.index');
        Route::get('/exports/show', [App\Http\Controllers\Exports\ExportsController::class, 'show'])->name('exports.show');
        Route::post('/exports/store', [App\Http\Controllers\Exports\ExportsController::class, 'store'])->name('exports.store');
        Route::put('/exports/update', [App\Http\Controllers\Exports\ExportsController::class, 'update'])->name('exports.update');
        Route::delete('/exports/destroy', [App\Http\Controllers\Exports\ExportsController::class, 'destroy'])->name('exports.destroy');
        Route::post('/exports/restore', [App\Http\Controllers\Exports\ExportsController::class, 'restore'])->name('exports.restore');
        Route::get('/exports/history', [App\Http\Controllers\Exports\ExportsController::class, 'history'])->name('exports.history');
    });
    Route::prefix('queues')->group(function () {
        Route::get('/queues/index', [App\Http\Controllers\Queues\QueuesController::class, 'index'])->name('queues.index');
        Route::get('/queues/show', [App\Http\Controllers\Queues\QueuesController::class, 'show'])->name('queues.show');
        Route::post('/queues/store', [App\Http\Controllers\Queues\QueuesController::class, 'store'])->name('queues.store');
        Route::put('/queues/update', [App\Http\Controllers\Queues\QueuesController::class, 'update'])->name('queues.update');
        Route::delete('/queues/destroy', [App\Http\Controllers\Queues\QueuesController::class, 'destroy'])->name('queues.destroy');
        Route::post('/queues/restore', [App\Http\Controllers\Queues\QueuesController::class, 'restore'])->name('queues.restore');
        Route::get('/queues/history', [App\Http\Controllers\Queues\QueuesController::class, 'history'])->name('queues.history');
    });
    Route::prefix('tags')->group(function () {
        Route::get('/tags/index', [App\Http\Controllers\Tags\TagsController::class, 'index'])->name('tags.index');
        Route::get('/tags/show', [App\Http\Controllers\Tags\TagsController::class, 'show'])->name('tags.show');
        Route::post('/tags/store', [App\Http\Controllers\Tags\TagsController::class, 'store'])->name('tags.store');
        Route::put('/tags/update', [App\Http\Controllers\Tags\TagsController::class, 'update'])->name('tags.update');
        Route::delete('/tags/destroy', [App\Http\Controllers\Tags\TagsController::class, 'destroy'])->name('tags.destroy');
        Route::post('/tags/restore', [App\Http\Controllers\Tags\TagsController::class, 'restore'])->name('tags.restore');
        Route::get('/tags/history', [App\Http\Controllers\Tags\TagsController::class, 'history'])->name('tags.history');
    });
    Route::prefix('macros')->group(function () {
        Route::get('/macros/index', [App\Http\Controllers\Macros\MacrosController::class, 'index'])->name('macros.index');
        Route::get('/macros/show', [App\Http\Controllers\Macros\MacrosController::class, 'show'])->name('macros.show');
        Route::post('/macros/store', [App\Http\Controllers\Macros\MacrosController::class, 'store'])->name('macros.store');
        Route::put('/macros/update', [App\Http\Controllers\Macros\MacrosController::class, 'update'])->name('macros.update');
        Route::delete('/macros/destroy', [App\Http\Controllers\Macros\MacrosController::class, 'destroy'])->name('macros.destroy');
        Route::post('/macros/restore', [App\Http\Controllers\Macros\MacrosController::class, 'restore'])->name('macros.restore');
        Route::get('/macros/history', [App\Http\Controllers\Macros\MacrosController::class, 'history'])->name('macros.history');
    });
    Route::prefix('webhooks')->group(function () {
        Route::get('/webhooks/index', [App\Http\Controllers\Webhooks\WebhooksController::class, 'index'])->name('webhooks.index');
        Route::get('/webhooks/show', [App\Http\Controllers\Webhooks\WebhooksController::class, 'show'])->name('webhooks.show');
        Route::post('/webhooks/store', [App\Http\Controllers\Webhooks\WebhooksController::class, 'store'])->name('webhooks.store');
        Route::put('/webhooks/update', [App\Http\Controllers\Webhooks\WebhooksController::class, 'update'])->name('webhooks.update');
        Route::delete('/webhooks/destroy', [App\Http\Controllers\Webhooks\WebhooksController::class, 'destroy'])->name('webhooks.destroy');
        Route::post('/webhooks/restore', [App\Http\Controllers\Webhooks\WebhooksController::class, 'restore'])->name('webhooks.restore');
        Route::get('/webhooks/history', [App\Http\Controllers\Webhooks\WebhooksController::class, 'history'])->name('webhooks.history');
    });
    Route::prefix('alerts')->group(function () {
        Route::get('/alerts/index', [App\Http\Controllers\Alerts\AlertsController::class, 'index'])->name('alerts.index');
        Route::get('/alerts/show', [App\Http\Controllers\Alerts\AlertsController::class, 'show'])->name('alerts.show');
        Route::post('/alerts/store', [App\Http\Controllers\Alerts\AlertsController::class, 'store'])->name('alerts.store');
        Route::put('/alerts/update', [App\Http\Controllers\Alerts\AlertsController::class, 'update'])->name('alerts.update');
        Route::delete('/alerts/destroy', [App\Http\Controllers\Alerts\AlertsController::class, 'destroy'])->name('alerts.destroy');
        Route::post('/alerts/restore', [App\Http\Controllers\Alerts\AlertsController::class, 'restore'])->name('alerts.restore');
        Route::get('/alerts/history', [App\Http\Controllers\Alerts\AlertsController::class, 'history'])->name('alerts.history');
    });
    Route::prefix('imports')->group(function () {
        Route::get('/imports/index', [App\Http\Controllers\Imports\ImportsController::class, 'index'])->name('imports.index');
        Route::get('/imports/show', [App\Http\Controllers\Imports\ImportsController::class, 'show'])->name('imports.show');
        Route::post('/imports/store', [App\Http\Controllers\Imports\ImportsController::class, 'store'])->name('imports.store');
        Route::put('/imports/update', [App\Http\Controllers\Imports\ImportsController::class, 'update'])->name('imports.update');
        Route::delete('/imports/destroy', [App\Http\Controllers\Imports\ImportsController::class, 'destroy'])->name('imports.destroy');
        Route::post('/imports/restore', [App\Http\Controllers\Imports\ImportsController::class, 'restore'])->name('imports.restore');
        Route::get('/imports/history', [App\Http\Controllers\Imports\ImportsController::class, 'history'])->name('imports.history');
    });
    Route::prefix('surveys')->group(function () {
        Route::get('/surveys/index', [App\Http\Controllers\Surveys\SurveysController::class, 'index'])->name('surveys.index');
        Route::get('/surveys/show', [App\Http\Controllers\Surveys\SurveysController::class, 'show'])->name('surveys.show');
        Route::post('/surveys/store', [App\Http\Controllers\Surveys\SurveysController::class, 'store'])->name('surveys.store');
        Route::put('/surveys/update', [App\Http\Controllers\Surveys\SurveysController::class, 'update'])->name('surveys.update');
        Route::delete('/surveys/destroy', [App\Http\Controllers\Surveys\SurveysController::class, 'destroy'])->name('surveys.destroy');
        Route::post('/surveys/restore', [App\Http\Controllers\Surveys\SurveysController::class, 'restore'])->name('surveys.restore');
        Route::get('/surveys/history', [App\Http\Controllers\Surveys\SurveysController::class, 'history'])->name('surveys.history');
    });
    Route::prefix('articles')->group(function () {
        Route::get('/articles/index', [App\Http\Controllers\Articles\ArticlesController::class, 'index'])->name('articles.index');
        Route::get('/articles/show', [App\Http\Controllers\Articles\ArticlesController::class, 'show'])->name('articles.show');
        Route::post('/articles/store', [App\Http\Controllers\Articles\ArticlesController::class, 'store'])->name('articles.store');
        Route::put('/articles/update', [App\Http\Controllers\Articles\ArticlesController::class, 'update'])->name('articles.update');
        Route::delete('/articles/destroy', [App\Http\Controllers\Articles\ArticlesController::class, 'destroy'])->name('articles.destroy');
        Route::post('/articles/restore', [App\Http\Controllers\Articles\ArticlesController::class, 'restore'])->name('articles.restore');
        Route::get('/articles/history', [App\Http\Controllers\Articles\ArticlesController::class, 'history'])->name('articles.history');
    });
    Route::prefix('sessions')->group(function () {
        Route::get('/sessions/index', [App\Http\Controllers\Sessions\SessionsController::class, 'index'])->name('sessions.index');
        Route::get('/sessions/show', [App\Http\Controllers\Sessions\SessionsController::class, 'show'])->name('sessions.show');
        Route::post('/sessions/store', [App\Http\Controllers\Sessions\SessionsController::class, 'store'])->name('sessions.store');
        Route::put('/sessions/update', [App\Http\Controllers\Sessions\SessionsController::class, 'update'])->name('sessions.update');
        Route::delete('/sessions/destroy', [App\Http\Controllers\Sessions\SessionsController::class, 'destroy'])->name('sessions.destroy');
        Route::post('/sessions/restore', [App\Http\Controllers\Sessions\SessionsController::class, 'restore'])->name('sessions.restore');
        Route::get('/sessions/history', [App\Http\Controllers\Sessions\SessionsController::class, 'history'])->name('sessions.history');
    });
});

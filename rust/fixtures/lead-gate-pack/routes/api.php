<?php

use App\Http\Controllers\Leads\LeadController;
use Illuminate\Support\Facades\Route;

Route::middleware('auth:sanctum')->prefix('my')->group(function () {
    Route::get('/leads', [LeadController::class, 'index'])->name('my.leads');
    Route::get('/leads/unread-count', [LeadController::class, 'unreadCount'])->name('my.leads.unread');
    Route::get('/leads/{lead}/messages', [LeadController::class, 'messages'])->name('my.leads.messages');
    Route::post('/leads/{lead}/messages', [LeadController::class, 'sendMessage'])->name('my.leads.messages.send');
    Route::post('/events/{shortHash}/lead', [LeadController::class, 'createLead'])->name('events.lead.create');
    Route::post('/events/{shortHash}/message', [LeadController::class, 'createLeadWithMessage'])->name('events.message.create');
    Route::get('/chats', [LeadController::class, 'myChats'])->name('my.chats');
    Route::get('/chats/unread-count', [LeadController::class, 'myChatsUnreadCount'])->name('my.chats.unread');
    Route::get('/chats/{lead}/messages', [LeadController::class, 'myChatMessages'])->name('my.chats.messages');
    Route::post('/chats/{lead}/messages', [LeadController::class, 'sendMessageToOrganizer'])->name('my.chats.messages.send');
});

Route::middleware('auth:sanctum')->prefix('workspace')->group(function () {
    Route::prefix('settings')->group(function () {
        Route::get('/settings/profile', [App\\Http\\Controllers\\User\\Settings\\ProfileSettingsController::class, 'show'])->name('settings.profile.show');
        Route::put('/settings/profile', [App\\Http\\Controllers\\User\\Settings\\ProfileSettingsController::class, 'update'])->name('settings.profile.update');
        Route::get('/settings/security', [App\\Http\\Controllers\\User\\Settings\\ProfileSettingsController::class, 'showSecurity'])->name('settings.security.show');
        Route::put('/settings/security', [App\\Http\\Controllers\\User\\Settings\\ProfileSettingsController::class, 'updateSecurity'])->name('settings.security.update');
        Route::get('/settings/notifications', [App\\Http\\Controllers\\User\\Settings\\ProfileSettingsController::class, 'showNotifications'])->name('settings.notifications.show');
        Route::put('/settings/notifications', [App\\Http\\Controllers\\User\\Settings\\ProfileSettingsController::class, 'updateNotifications'])->name('settings.notifications.update');
        Route::delete('/settings/sessions', [App\\Http\\Controllers\\User\\Settings\\ProfileSettingsController::class, 'revokeSessions'])->name('settings.sessions.revoke');
    });
    Route::prefix('catalog')->group(function () {
        Route::get('/catalog/events', [App\\Http\\Controllers\\Events\\EventCatalogController::class, 'index'])->name('catalog.events.index');
        Route::get('/catalog/events/{slug}', [App\\Http\\Controllers\\Events\\EventCatalogController::class, 'show'])->name('catalog.events.show');
        Route::get('/catalog/categories', [App\\Http\\Controllers\\Events\\EventCatalogController::class, 'categories'])->name('catalog.categories.index');
        Route::get('/catalog/categories/{slug}', [App\\Http\\Controllers\\Events\\EventCatalogController::class, 'category'])->name('catalog.categories.show');
        Route::get('/catalog/cities', [App\\Http\\Controllers\\Events\\EventCatalogController::class, 'cities'])->name('catalog.cities.index');
        Route::get('/catalog/cities/{slug}', [App\\Http\\Controllers\\Events\\EventCatalogController::class, 'city'])->name('catalog.cities.show');
        Route::get('/catalog/places/{slug}', [App\\Http\\Controllers\\Events\\EventCatalogController::class, 'place'])->name('catalog.places.show');
    });
    Route::prefix('billing')->group(function () {
        Route::get('/billing/invoices', [App\\Http\\Controllers\\Billing\\InvoiceController::class, 'index'])->name('billing.invoices.index');
        Route::get('/billing/invoices/{invoice}', [App\\Http\\Controllers\\Billing\\InvoiceController::class, 'show'])->name('billing.invoices.show');
        Route::post('/billing/invoices/{invoice}/pay', [App\\Http\\Controllers\\Billing\\InvoiceController::class, 'pay'])->name('billing.invoices.pay');
        Route::post('/billing/invoices/{invoice}/cancel', [App\\Http\\Controllers\\Billing\\InvoiceController::class, 'cancel'])->name('billing.invoices.cancel');
        Route::get('/billing/receipts', [App\\Http\\Controllers\\Billing\\InvoiceController::class, 'receipts'])->name('billing.receipts.index');
        Route::get('/billing/receipts/{receipt}', [App\\Http\\Controllers\\Billing\\InvoiceController::class, 'receipt'])->name('billing.receipts.show');
        Route::get('/billing/balance', [App\\Http\\Controllers\\Billing\\InvoiceController::class, 'balance'])->name('billing.balance.show');
    });
    Route::prefix('support')->group(function () {
        Route::get('/support/tickets', [App\\Http\\Controllers\\Support\\TicketController::class, 'index'])->name('support.tickets.index');
        Route::post('/support/tickets', [App\\Http\\Controllers\\Support\\TicketController::class, 'store'])->name('support.tickets.store');
        Route::get('/support/tickets/{ticket}', [App\\Http\\Controllers\\Support\\TicketController::class, 'show'])->name('support.tickets.show');
        Route::post('/support/tickets/{ticket}/reply', [App\\Http\\Controllers\\Support\\TicketController::class, 'reply'])->name('support.tickets.reply');
        Route::post('/support/tickets/{ticket}/close', [App\\Http\\Controllers\\Support\\TicketController::class, 'close'])->name('support.tickets.close');
        Route::get('/support/faq', [App\\Http\\Controllers\\Support\\TicketController::class, 'faq'])->name('support.faq.index');
        Route::get('/support/faq/{article}', [App\\Http\\Controllers\\Support\\TicketController::class, 'article'])->name('support.faq.show');
    });
    Route::prefix('media')->group(function () {
        Route::post('/media/uploads', [App\\Http\\Controllers\\Media\\UploadController::class, 'store'])->name('media.uploads.store');
        Route::get('/media/uploads/{upload}', [App\\Http\\Controllers\\Media\\UploadController::class, 'show'])->name('media.uploads.show');
        Route::delete('/media/uploads/{upload}', [App\\Http\\Controllers\\Media\\UploadController::class, 'destroy'])->name('media.uploads.destroy');
        Route::post('/media/uploads/{upload}/confirm', [App\\Http\\Controllers\\Media\\UploadController::class, 'confirm'])->name('media.uploads.confirm');
        Route::get('/media/gallery', [App\\Http\\Controllers\\Media\\UploadController::class, 'gallery'])->name('media.gallery.index');
        Route::post('/media/gallery/{item}/cover', [App\\Http\\Controllers\\Media\\UploadController::class, 'cover'])->name('media.gallery.cover');
        Route::delete('/media/gallery/{item}', [App\\Http\\Controllers\\Media\\UploadController::class, 'remove'])->name('media.gallery.remove');
    });
    Route::prefix('analytics')->group(function () {
        Route::get('/analytics/overview', [App\\Http\\Controllers\\Analytics\\ReportController::class, 'overview'])->name('analytics.overview');
        Route::get('/analytics/events', [App\\Http\\Controllers\\Analytics\\ReportController::class, 'events'])->name('analytics.events');
        Route::get('/analytics/events/{event}', [App\\Http\\Controllers\\Analytics\\ReportController::class, 'event'])->name('analytics.events.show');
        Route::get('/analytics/referrals', [App\\Http\\Controllers\\Analytics\\ReportController::class, 'referrals'])->name('analytics.referrals');
        Route::get('/analytics/payouts', [App\\Http\\Controllers\\Analytics\\ReportController::class, 'payouts'])->name('analytics.payouts');
        Route::get('/analytics/export', [App\\Http\\Controllers\\Analytics\\ReportController::class, 'export'])->name('analytics.export');
        Route::post('/analytics/export/schedule', [App\\Http\\Controllers\\Analytics\\ReportController::class, 'schedule'])->name('analytics.export.schedule');
    });
    Route::prefix('admin')->group(function () {
        Route::get('/admin/dashboard', [App\\Http\\Controllers\\Admin\\DashboardController::class, 'index'])->name('admin.dashboard.index');
        Route::get('/admin/users', [App\\Http\\Controllers\\Admin\\DashboardController::class, 'users'])->name('admin.users.index');
        Route::get('/admin/users/{user}', [App\\Http\\Controllers\\Admin\\DashboardController::class, 'user'])->name('admin.users.show');
        Route::post('/admin/users/{user}/block', [App\\Http\\Controllers\\Admin\\DashboardController::class, 'block'])->name('admin.users.block');
        Route::post('/admin/users/{user}/unblock', [App\\Http\\Controllers\\Admin\\DashboardController::class, 'unblock'])->name('admin.users.unblock');
        Route::get('/admin/events', [App\\Http\\Controllers\\Admin\\DashboardController::class, 'events'])->name('admin.events.index');
        Route::get('/admin/events/{event}/approve', [App\\Http\\Controllers\\Admin\\DashboardController::class, 'approve'])->name('admin.events.approve');
    });
    Route::prefix('notifications')->group(function () {
        Route::get('/notifications', [App\Http\Controllers\Api\NotificationsController::class, 'index'])->name('notifications.index');
        Route::get('/notifications/{id}', [App\Http\Controllers\Api\NotificationsController::class, 'show'])->name('notifications.show');
        Route::post('/notifications', [App\Http\Controllers\Api\NotificationsController::class, 'store'])->name('notifications.store');
        Route::put('/notifications/{id}', [App\Http\Controllers\Api\NotificationsController::class, 'update'])->name('notifications.update');
        Route::delete('/notifications/{id}', [App\Http\Controllers\Api\NotificationsController::class, 'destroy'])->name('notifications.destroy');
    });
    Route::prefix('search')->group(function () {
        Route::get('/search', [App\Http\Controllers\Api\SearchController::class, 'index'])->name('search.index');
        Route::get('/search/{id}', [App\Http\Controllers\Api\SearchController::class, 'show'])->name('search.show');
        Route::post('/search', [App\Http\Controllers\Api\SearchController::class, 'store'])->name('search.store');
        Route::put('/search/{id}', [App\Http\Controllers\Api\SearchController::class, 'update'])->name('search.update');
        Route::delete('/search/{id}', [App\Http\Controllers\Api\SearchController::class, 'destroy'])->name('search.destroy');
    });
    Route::prefix('favorites')->group(function () {
        Route::get('/favorites', [App\Http\Controllers\Api\FavoritesController::class, 'index'])->name('favorites.index');
        Route::get('/favorites/{id}', [App\Http\Controllers\Api\FavoritesController::class, 'show'])->name('favorites.show');
        Route::post('/favorites', [App\Http\Controllers\Api\FavoritesController::class, 'store'])->name('favorites.store');
        Route::put('/favorites/{id}', [App\Http\Controllers\Api\FavoritesController::class, 'update'])->name('favorites.update');
        Route::delete('/favorites/{id}', [App\Http\Controllers\Api\FavoritesController::class, 'destroy'])->name('favorites.destroy');
    });
    Route::prefix('subscriptions')->group(function () {
        Route::get('/subscriptions', [App\Http\Controllers\Api\SubscriptionsController::class, 'index'])->name('subscriptions.index');
        Route::get('/subscriptions/{id}', [App\Http\Controllers\Api\SubscriptionsController::class, 'show'])->name('subscriptions.show');
        Route::post('/subscriptions', [App\Http\Controllers\Api\SubscriptionsController::class, 'store'])->name('subscriptions.store');
        Route::put('/subscriptions/{id}', [App\Http\Controllers\Api\SubscriptionsController::class, 'update'])->name('subscriptions.update');
        Route::delete('/subscriptions/{id}', [App\Http\Controllers\Api\SubscriptionsController::class, 'destroy'])->name('subscriptions.destroy');
    });
    Route::prefix('payouts')->group(function () {
        Route::get('/payouts', [App\Http\Controllers\Api\PayoutsController::class, 'index'])->name('payouts.index');
        Route::get('/payouts/{id}', [App\Http\Controllers\Api\PayoutsController::class, 'show'])->name('payouts.show');
        Route::post('/payouts', [App\Http\Controllers\Api\PayoutsController::class, 'store'])->name('payouts.store');
        Route::put('/payouts/{id}', [App\Http\Controllers\Api\PayoutsController::class, 'update'])->name('payouts.update');
        Route::delete('/payouts/{id}', [App\Http\Controllers\Api\PayoutsController::class, 'destroy'])->name('payouts.destroy');
    });
    Route::prefix('promocodes')->group(function () {
        Route::get('/promocodes', [App\Http\Controllers\Api\PromocodesController::class, 'index'])->name('promocodes.index');
        Route::get('/promocodes/{id}', [App\Http\Controllers\Api\PromocodesController::class, 'show'])->name('promocodes.show');
        Route::post('/promocodes', [App\Http\Controllers\Api\PromocodesController::class, 'store'])->name('promocodes.store');
        Route::put('/promocodes/{id}', [App\Http\Controllers\Api\PromocodesController::class, 'update'])->name('promocodes.update');
        Route::delete('/promocodes/{id}', [App\Http\Controllers\Api\PromocodesController::class, 'destroy'])->name('promocodes.destroy');
    });
    Route::prefix('tags')->group(function () {
        Route::get('/tags', [App\Http\Controllers\Api\TagsController::class, 'index'])->name('tags.index');
        Route::get('/tags/{id}', [App\Http\Controllers\Api\TagsController::class, 'show'])->name('tags.show');
        Route::post('/tags', [App\Http\Controllers\Api\TagsController::class, 'store'])->name('tags.store');
        Route::put('/tags/{id}', [App\Http\Controllers\Api\TagsController::class, 'update'])->name('tags.update');
        Route::delete('/tags/{id}', [App\Http\Controllers\Api\TagsController::class, 'destroy'])->name('tags.destroy');
    });
    Route::prefix('reviews')->group(function () {
        Route::get('/reviews', [App\Http\Controllers\Api\ReviewsController::class, 'index'])->name('reviews.index');
        Route::get('/reviews/{id}', [App\Http\Controllers\Api\ReviewsController::class, 'show'])->name('reviews.show');
        Route::post('/reviews', [App\Http\Controllers\Api\ReviewsController::class, 'store'])->name('reviews.store');
        Route::put('/reviews/{id}', [App\Http\Controllers\Api\ReviewsController::class, 'update'])->name('reviews.update');
        Route::delete('/reviews/{id}', [App\Http\Controllers\Api\ReviewsController::class, 'destroy'])->name('reviews.destroy');
    });
    Route::prefix('messages')->group(function () {
        Route::get('/messages', [App\Http\Controllers\Api\MessagesController::class, 'index'])->name('messages.index');
        Route::get('/messages/{id}', [App\Http\Controllers\Api\MessagesController::class, 'show'])->name('messages.show');
        Route::post('/messages', [App\Http\Controllers\Api\MessagesController::class, 'store'])->name('messages.store');
        Route::put('/messages/{id}', [App\Http\Controllers\Api\MessagesController::class, 'update'])->name('messages.update');
        Route::delete('/messages/{id}', [App\Http\Controllers\Api\MessagesController::class, 'destroy'])->name('messages.destroy');
    });
    Route::prefix('tickets')->group(function () {
        Route::get('/tickets', [App\Http\Controllers\Api\TicketsController::class, 'index'])->name('tickets.index');
        Route::get('/tickets/{id}', [App\Http\Controllers\Api\TicketsController::class, 'show'])->name('tickets.show');
        Route::post('/tickets', [App\Http\Controllers\Api\TicketsController::class, 'store'])->name('tickets.store');
        Route::put('/tickets/{id}', [App\Http\Controllers\Api\TicketsController::class, 'update'])->name('tickets.update');
        Route::delete('/tickets/{id}', [App\Http\Controllers\Api\TicketsController::class, 'destroy'])->name('tickets.destroy');
    });
    Route::prefix('deliveries')->group(function () {
        Route::get('/deliveries', [App\Http\Controllers\Api\DeliveriesController::class, 'index'])->name('deliveries.index');
        Route::get('/deliveries/{id}', [App\Http\Controllers\Api\DeliveriesController::class, 'show'])->name('deliveries.show');
        Route::post('/deliveries', [App\Http\Controllers\Api\DeliveriesController::class, 'store'])->name('deliveries.store');
        Route::put('/deliveries/{id}', [App\Http\Controllers\Api\DeliveriesController::class, 'update'])->name('deliveries.update');
        Route::delete('/deliveries/{id}', [App\Http\Controllers\Api\DeliveriesController::class, 'destroy'])->name('deliveries.destroy');
    });
    Route::prefix('templates')->group(function () {
        Route::get('/templates', [App\Http\Controllers\Api\TemplatesController::class, 'index'])->name('templates.index');
        Route::get('/templates/{id}', [App\Http\Controllers\Api\TemplatesController::class, 'show'])->name('templates.show');
        Route::post('/templates', [App\Http\Controllers\Api\TemplatesController::class, 'store'])->name('templates.store');
        Route::put('/templates/{id}', [App\Http\Controllers\Api\TemplatesController::class, 'update'])->name('templates.update');
        Route::delete('/templates/{id}', [App\Http\Controllers\Api\TemplatesController::class, 'destroy'])->name('templates.destroy');
    });
    Route::prefix('webhooks')->group(function () {
        Route::get('/webhooks', [App\Http\Controllers\Api\WebhooksController::class, 'index'])->name('webhooks.index');
        Route::get('/webhooks/{id}', [App\Http\Controllers\Api\WebhooksController::class, 'show'])->name('webhooks.show');
        Route::post('/webhooks', [App\Http\Controllers\Api\WebhooksController::class, 'store'])->name('webhooks.store');
        Route::put('/webhooks/{id}', [App\Http\Controllers\Api\WebhooksController::class, 'update'])->name('webhooks.update');
        Route::delete('/webhooks/{id}', [App\Http\Controllers\Api\WebhooksController::class, 'destroy'])->name('webhooks.destroy');
    });
    Route::prefix('integrations')->group(function () {
        Route::get('/integrations', [App\Http\Controllers\Api\IntegrationsController::class, 'index'])->name('integrations.index');
        Route::get('/integrations/{id}', [App\Http\Controllers\Api\IntegrationsController::class, 'show'])->name('integrations.show');
        Route::post('/integrations', [App\Http\Controllers\Api\IntegrationsController::class, 'store'])->name('integrations.store');
        Route::put('/integrations/{id}', [App\Http\Controllers\Api\IntegrationsController::class, 'update'])->name('integrations.update');
        Route::delete('/integrations/{id}', [App\Http\Controllers\Api\IntegrationsController::class, 'destroy'])->name('integrations.destroy');
    });
    Route::prefix('exports')->group(function () {
        Route::get('/exports', [App\Http\Controllers\Api\ExportsController::class, 'index'])->name('exports.index');
        Route::get('/exports/{id}', [App\Http\Controllers\Api\ExportsController::class, 'show'])->name('exports.show');
        Route::post('/exports', [App\Http\Controllers\Api\ExportsController::class, 'store'])->name('exports.store');
        Route::put('/exports/{id}', [App\Http\Controllers\Api\ExportsController::class, 'update'])->name('exports.update');
        Route::delete('/exports/{id}', [App\Http\Controllers\Api\ExportsController::class, 'destroy'])->name('exports.destroy');
    });
});

Route::get('/health', [App\Http\Controllers\HealthController::class, 'show'])->name('health');
Route::get('/sitemap.xml', [App\Http\Controllers\SitemapController::class, 'index'])->name('sitemap');

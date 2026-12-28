<?php

use App\Http\Controllers\TicketController;
use Illuminate\Support\Facades\Route;

Route::middleware('auth:sanctum')->group(function () {
    Route::get('/my/tickets', [TicketController::class, 'index'])->name('my.tickets');
    Route::get('/my/tickets/{ticket}/messages', [TicketController::class, 'messages']);
});

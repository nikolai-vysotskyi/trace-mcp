<?php

use App\Http\Controllers\LeadController;
use Illuminate\Support\Facades\Route;

Route::middleware('auth:sanctum')->group(function () {
    Route::get('/my/leads', [LeadController::class, 'index'])->name('my.leads');
    Route::get('/my/leads/{lead}/messages', [LeadController::class, 'messages']);
});

<?php

namespace App\Http\Controllers\User;

use App\Http\Controllers\Controller;
use App\Models\User\EmailVerificationCode;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

class EmailVerificationController extends Controller
{
    public function send(Request $request): JsonResponse
    {
        $user = $request->user();

        $code = EmailVerificationCode::issueFor($user);

        return response()->json(['sent' => true, 'expires_at' => $code->expires_at]);
    }

    public function verify(Request $request): JsonResponse
    {
        $data = $request->validate(['code' => ['required', 'string', 'size:6']]);

        $user = $request->user();

        if (!$user->verifyEmailCode($data['code'])) {
            return response()->json(['error' => 'Неверный код'], 422);
        }

        return response()->json(['verified' => true]);
    }
}

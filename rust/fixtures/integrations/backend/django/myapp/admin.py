from django.contrib import admin
from .models import User, Post, Role, Tag


@admin.register(User)
class UserAdmin(admin.ModelAdmin):
    list_display = ['name', 'email']


admin.site.register(Post)
admin.site.register([Role, Tag], TagAdmin)

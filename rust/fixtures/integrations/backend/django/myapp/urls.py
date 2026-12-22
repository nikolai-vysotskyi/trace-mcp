from django.urls import path, include
from . import views

urlpatterns = [
    path('users/', views.UserListView.as_view(), name='user-list'),
    path('users/<int:pk>/', views.UserDetailView.as_view(), name='user-detail'),
    path('api/', include('myapp.api.urls')),
    re_path(r'^reports/(?P<pk>\d+)/$', views.report_view, name='report'),
    path('namespaced/', include(('myapp.urls', 'myapp'), namespace='myapp')),
]

from django.urls import path, re_path, include
from . import views

urlpatterns = [
    path('', views.home, name='home'),
    path('users/<int:pk>/', views.UserView.as_view(), name='user-detail'),
    path('articles/<int:year>/', views.year_archive, name='archive'),
    path('api/', include('api.urls')),
    re_path(r'^reports/(?P<pk>\d+)/$', views.report, name='report'),
]

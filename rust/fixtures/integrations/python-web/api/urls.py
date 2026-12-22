from rest_framework import routers

router = routers.DefaultRouter()
router.register(r'items', ItemViewSet, basename='item')

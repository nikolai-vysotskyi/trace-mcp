from flask import Flask, Blueprint

app = Flask(__name__)
blueprint = Blueprint('api', __name__)


@app.route('/health')
def health():
    return 'ok'


@app.route('/users', methods=['GET', 'POST'])
def users():
    return '[]'


@app.route('/users/<int:user_id>', methods=['DELETE'])
def delete_user(user_id):
    return ''


@app.before_request
def before_request():
    pass


@app.errorhandler(404)
def not_found(error):
    return 'missing', 404


@blueprint.route('/blueprint', methods=['POST'])
def blueprint_route():
    return ''


app.register_blueprint(blueprint, url_prefix='/api')

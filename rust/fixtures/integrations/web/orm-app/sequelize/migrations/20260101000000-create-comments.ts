export async function up(queryInterface: any, Sequelize: any) {
  await queryInterface.createTable('comments', {
    id: { type: Sequelize.INTEGER, primaryKey: true, autoIncrement: true },
    body: { type: Sequelize.TEXT, allowNull: false },
  });
}

//! Generate a sample DuckDB file for manual acceptance runs.
//!
//! Usage: `cargo run -p app-service --example mkdb -- target/qa/sample.duckdb`

fn main() {
  let path = std::env::args()
    .nth(1)
    .expect("usage: mkdb <output.duckdb>");

  let _ = std::fs::remove_file(&path);
  if let Some(parent) = std::path::Path::new(&path).parent() {
    let _ = std::fs::create_dir_all(parent);
  }

  let conn = duckdb::Connection::open(&path).expect("open duckdb");
  conn
    .execute_batch(
      "create table users (id integer, name varchar, score double, joined date);
       insert into users values
         (1,'alice',91.5,'2024-01-01'),
         (2,'bob',78.25,'2024-02-15'),
         (3,'carol',null,'2024-03-20'),
         (4,'dave',88.0,'2024-05-05'),
         (5,'eve',66.75,'2024-06-01');
       create view top_users as select * from users where score > 80;",
    )
    .expect("seed data");

  println!("created {path}");
}

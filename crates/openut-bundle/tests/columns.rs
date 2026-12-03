use openut_bundle::{Column, Columns, CsvReader, Date, TimeConfig, Unit};

fn config() -> TimeConfig {
    TimeConfig {
        date: Date::new(2026, 12, 3).unwrap(),
        utc_offset_minutes: 0,
    }
}

#[test]
fn the_real_180_column_header_finds_every_logical_field_and_accepts_only_one_empty_extra_field() {
    let readme = include_str!("../../../tests/fixtures/bundle/README.md");
    let header = readme
        .lines()
        .find(|line| line.starts_with("FrameID,Timestamp,"))
        .unwrap();
    let names: Vec<_> = header.split(',').collect();
    assert_eq!(names.len(), 180);
    let mut fields = vec!["0"; 180];
    for (name, value) in [
        ("SYS_ENQTS", "12-03 01:00:49.734"),
        ("pose_tracking_status", "200"),
        ("IMU_pose_x", "1234.5"),
        ("IMU_pose_y", "2000"),
        ("IMU_pose_z", "-3000"),
        ("CV_pose_x (mm)", "1234.5"),
        ("CV_pose_y", "2000"),
        ("CV_pose_z", "-3000"),
        ("IMU_Yaw", "180"),
        ("IMU_Pitch", "90"),
        ("IMU_Roll", "-180"),
        ("MapState", "MAP_REUSE_OK"),
    ] {
        fields[names.iter().position(|found| *found == name).unwrap()] = value;
    }
    let row = fields.join(",");
    let input = format!("{header}\n{row},\n{row},,\n{row},not-empty\n{row}\n");
    let mut reader = CsvReader::new(input.as_bytes().chunks(17), Columns::default(), config());
    let rows = reader.by_ref().collect::<Result<Vec<_>, _>>().unwrap();
    let report = reader.columns_report().unwrap();
    assert_eq!(report.found, Column::ALL);
    assert!(report.missing.is_empty());
    assert_eq!(reader.stats().rows, 2);
    assert_eq!(reader.stats().unparsed, 2);
    assert_eq!(rows[0].vector(Column::ImuPos), Some([1.2345, 2.0, -3.0]));
    assert_eq!(rows[0].vector(Column::CvPos), Some([1.2345, 2.0, -3.0]));
    assert_eq!(
        rows[0].vector(Column::ImuRot),
        Some([
            std::f64::consts::PI,
            std::f64::consts::FRAC_PI_2,
            -std::f64::consts::PI
        ])
    );
    assert_eq!(rows[0].map_state(), Some("MAP_REUSE_OK"));
}

#[test]
fn pure_column_overrides_change_names_and_units_without_partial_invalid_updates() {
    let mut columns = Columns::default();
    columns.set_names(Column::Time, [" time value "]).unwrap();
    columns.set_names(Column::Status, ["state"]).unwrap();
    columns.set_names(Column::ImuPos, ["x", "y", "z"]).unwrap();
    columns
        .set_names(Column::ImuRot, ["yaw", "pitch", "roll"])
        .unwrap();
    columns.set_unit(Column::ImuPos, Unit::Metres).unwrap();
    columns.set_unit(Column::ImuRot, Unit::Radians).unwrap();
    let expected = columns.clone();
    assert!(columns.set_names(Column::ImuPos, ["x"]).is_err());
    assert!(columns.set_names(Column::Time, [" "]).is_err());
    assert!(columns.set_unit(Column::Status, Unit::Degrees).is_err());
    assert_eq!(columns, expected);
    let input = " time value ,state,x,y,z,inlier,yaw,pitch,roll\n0,200,1234.5,2,3,80,1.5,0.5,-2\n";
    let mut reader = CsvReader::new([input.as_bytes()].into_iter(), columns, config());
    let row = reader.next().unwrap().unwrap();
    assert_eq!(row.vector(Column::ImuPos), Some([1234.5, 2.0, 3.0]));
    assert_eq!(row.vector(Column::ImuRot), Some([1.5, 0.5, -2.0]));
    assert!(
        reader
            .columns_report()
            .unwrap()
            .missing
            .contains(&Column::CvPos)
    );
}
